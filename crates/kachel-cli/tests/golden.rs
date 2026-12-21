//! Golden tests at the CLI seam. Every directory under `tests/golden/` (repo root) that contains a
//! file `cmd` is a case: `cmd` holds one line of arguments for `kachel`, run with the case directory
//! as working directory. The expected `stdout`, `stderr` and `exit` files next to it are compared
//! with the actual output. A missing expected file means empty output (`stdout`, `stderr`) or exit
//! code 0 (`exit`). With `UPDATE_GOLDEN=1` the expected files are rewritten instead.
//!
//! Every case runs on the default backend, the JIT (ADR 0059, point 1). The differential pass (M3-01) runs a `run`, `test`
//! or `render` case without a `steps` file, an `env` file or a `--backend` flag a second time with `--backend=interp`, the
//! oracle, against the same expected files. The expected `stderr` of such a run may hold W0011 (the JIT refused a construct
//! and the run fell back to the interpreter, ADR 0059, point 2): the interpreter does not print it, so those lines are left
//! out of the comparison. The interpreter pass only compares; blessing never runs it, so it never writes its output.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const GOLDEN_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden");

/// Applied to stdout and stderr before comparing, on both sides. It masks the timings of the JSON outputs: the number after
/// `"duration_ms": ` (`kachel test --json`), or after `"compile_ms": `, `"min": ` and `"median": ` (`kachel bench --json`)
/// becomes 0.
fn normalize(output: &str) -> String {
    const KEYS: &[&str] = &["\"duration_ms\":", "\"compile_ms\":", "\"min\":", "\"median\":"];
    let mut out = String::with_capacity(output.len());
    let mut rest = output;
    while let Some((at, key)) = KEYS.iter().filter_map(|key| rest.find(key).map(|at| (at, *key))).min() {
        let (head, tail) = rest.split_at(at + key.len());
        out.push_str(head);
        // The spacing after the colon stays as it is (pretty or compact JSON).
        let value = tail.trim_start_matches(' ');
        out.push_str(&tail[..tail.len() - value.len()]);
        out.push('0');
        rest = value.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
    }
    out.push_str(rest);
    out
}

/// The actual result of one case.
struct Actual {
    stdout: String,
    stderr: String,
    /// The exit code as text, without a newline.
    exit: String,
    /// The steps of a `steps` file that did not match their expectation (see `step_mismatch`).
    step_problems: Vec<String>,
}

/// One line of a `steps` file without its `! ` prefix, and whether the step is expected to fail. The prefix marks a step
/// whose error is the expected result (an error test of the shell): without it, a failing step fails the case.
fn parse_step(line: &str) -> (bool, &str) {
    let trimmed = line.trim();
    match trimmed.strip_prefix("! ") {
        Some(rest) => (true, rest.trim_start()),
        None => (false, trimmed),
    }
}

/// Whether a step failed: a non-zero exit, or an error (`error[`) printed on either stream.
fn step_failed(success: bool, output: &str) -> bool {
    !success || output.contains("error[")
}

/// Whether a step contradicts its expectation: a step marked `!` must fail, any other step must not.
fn step_mismatch(expect_failure: bool, failed: bool) -> bool {
    expect_failure != failed
}

fn collect_cases(dir: &Path, cases: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.expect("readable directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.join("cmd").is_file() {
                cases.push(path.clone());
            }
            collect_cases(&path, cases);
        }
    }
}

/// A `kachel` command for a case: its arguments, run in the case directory with the variables of its `env` file.
fn case_command(dir: &Path, args: &[String], extra: &[(String, String)]) -> Command {
    // A case never reaches the niri of the developer's session: without a socket the niri service has no backend (W0002).
    // A case may name its own variables in an `env` file, one `NAME=VALUE` per line (for example a socket that does not exist).
    let mut command = Command::new(env!("CARGO_BIN_EXE_kachel"));
    // The display of the developer's session is not used either: a run without `--headless` shows its bars there (ADR 0032).
    // Every case runs with the leak check (ADR 0054, point 6): a run that ends with a heap object alive exits with 70.
    // Every case also runs the aarch64 cross check (ADR 0059, point 3): a failing lowering is an unexpected stderr line.
    // The renderer is the CPU path unless the case or `extra` names another one (M4-10): a developer's shell does not decide.
    command
        .args(args)
        .env("KACHEL_LEAK_CHECK", "1")
        .env("KACHEL_JIT_CROSS_CHECK", "1")
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("KACHEL_RENDERER")
        .env_remove("VK_ICD_FILENAMES")
        .current_dir(dir);
    if let Ok(env) = fs::read_to_string(dir.join("env")) {
        for line in env.lines().filter(|line| !line.trim().is_empty()) {
            let (name, value) = line
                .split_once('=')
                .unwrap_or_else(|| panic!("a line of {} is not NAME=VALUE: {line}", dir.join("env").display()));
            command.env(name, value);
        }
    }
    for (name, value) in extra {
        command.env(name, value);
    }
    command
}

/// Kills the shell of an `inspect` case when it goes out of scope, also when the case fails (ADR 0031).
struct Shell(Child);

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The socket of the shell of an `inspect` case: a short path in the temporary directory (Unix socket paths are short).
fn case_socket() -> PathBuf {
    std::env::temp_dir().join(format!("kachel-golden-{}", std::process::id())).join("s.sock")
}

/// An `inspect` case (`steps` file, ADR 0031). `cmd` starts a shell with `{socket}` for its socket, in the background. The
/// steps (one `kachel` argument line each, `{socket}` replaced) run in order; their transcript is the stdout. The stderr of
/// the shell is the stderr. The shell is killed at the end, also on failure.
fn run_steps(dir: &Path, cmd: &str, steps: &str, extra: &[(String, String)]) -> Actual {
    let socket = case_socket();
    let scratch = socket.parent().expect("the socket has a directory").to_path_buf();
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).expect("a scratch directory for the socket");
    let substitute = |line: &str| line.replace("{socket}", &socket.display().to_string());
    let shell_args: Vec<String> = substitute(cmd).split_whitespace().map(str::to_string).collect();
    let shell_err = fs::File::create(scratch.join("shell.err")).expect("a file for the stderr of the shell");
    let child = case_command(dir, &shell_args, extra)
        .stdout(Stdio::null())
        .stderr(shell_err)
        .spawn()
        .expect("the shell starts");
    let mut shell = Shell(child);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !socket.exists() {
        if let Ok(Some(status)) = shell.0.try_wait() {
            panic!("the shell exited before it opened its socket ({status})");
        }
        assert!(Instant::now() < deadline, "the shell did not open {} within 30 s", socket.display());
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut transcript = String::new();
    let mut step_problems = Vec::new();
    for line in steps.lines().filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#')) {
        let (expect_failure, command) = parse_step(line);
        let args: Vec<String> = substitute(command).split_whitespace().map(str::to_string).collect();
        let output = case_command(dir, &args, extra).output().expect("kachel runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        transcript.push_str(&format!("$ {command}\n"));
        transcript.push_str(&stdout);
        transcript.push_str(&stderr);
        if !output.status.success() {
            transcript.push_str(&format!("exit {}\n", output.status.code().unwrap_or(-1)));
        }
        let failed = step_failed(output.status.success(), &format!("{stdout}{stderr}"));
        if step_mismatch(expect_failure, failed) {
            let expectation = if expect_failure { "was marked `!` and should fail" } else { "failed" };
            step_problems.push(format!("  step `{command}` {expectation}"));
        }
    }
    shell.0.kill().expect("the shell is killed");
    shell.0.wait().expect("the shell is reaped");
    let stderr = fs::read_to_string(scratch.join("shell.err")).unwrap_or_default();
    let _ = fs::remove_dir_all(&scratch);
    drop(shell);
    Actual { stdout: normalize(&transcript), stderr: normalize(&stderr), exit: "0".to_string(), step_problems }
}

/// Runs a case. `backend` is a flag inserted right after the subcommand (the interpreter pass passes `--backend=interp`).
/// `extra` are variables for the `kachel` processes of the case (the GPU cross-check passes the renderer).
fn run_case(dir: &Path, backend: Option<&str>, extra: &[(String, String)]) -> Actual {
    let cmd =
        fs::read_to_string(dir.join("cmd")).unwrap_or_else(|e| panic!("cannot read cmd in {}: {e}", dir.display()));
    if let Ok(steps) = fs::read_to_string(dir.join("steps")) {
        return run_steps(dir, &cmd, &steps, extra);
    }
    let mut args: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
    if let Some(flag) = backend {
        args.insert(1, flag.to_string());
    }
    let output = case_command(dir, &args, extra).output().expect("kachel runs");
    Actual {
        stdout: normalize(&String::from_utf8_lossy(&output.stdout)),
        stderr: normalize(&String::from_utf8_lossy(&output.stderr)),
        exit: output.status.code().unwrap_or(-1).to_string(),
        step_problems: Vec::new(),
    }
}

/// A pixel of a cross-checked PNG differs when one of its channels differs by more than this (ADR 0060, M4-10).
const CHANNEL_TOLERANCE: u8 = 48;

/// The share of pixels of a cross-checked PNG that may differ: 1.0 % (ADR 0060, M4-10).
const MAX_DIFFERING_PERCENT: f64 = 1.0;

/// A case in `gpu_known_differences.txt` may exceed its listed share by this many points, at most (M4-10).
const KNOWN_SLACK_PERCENT: f64 = 0.10;

/// The file that lists the known differences of the GPU cross-check, next to the golden cases (M4-10).
const KNOWN_DIFFERENCES: &str = "gpu_known_differences.txt";

/// How two PNGs of the same render compare: the pixels that differ beyond `CHANNEL_TOLERANCE`, the largest channel
/// difference of any pixel, and the first differing pixel as (x, y, CPU RGBA, GPU RGBA).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PngDifference {
    pixels: usize,
    differing: usize,
    max_channel: u8,
    first: Option<(u32, u32, [u8; 4], [u8; 4])>,
}

impl PngDifference {
    /// The share of differing pixels, in percent.
    fn percent(&self) -> f64 {
        100.0 * self.differing as f64 / self.pixels as f64
    }
}

/// The verdict for a PNG whose share of differing pixels is `percent`, given its entry in the known list (if any).
/// Unlisted cases keep the limit; a listed case passes up to its listed share plus `KNOWN_SLACK_PERCENT`; a listed case
/// that passes the limit is stale and must leave the list.
fn known_verdict(percent: f64, known: Option<f64>) -> Result<(), String> {
    match known {
        None if percent <= MAX_DIFFERING_PERCENT => Ok(()),
        None => Err(format!("over the {MAX_DIFFERING_PERCENT:.2} % limit")),
        Some(_) if percent <= MAX_DIFFERING_PERCENT => Err(format!(
            "stale: it passes the {MAX_DIFFERING_PERCENT:.2} % limit now, remove it from {KNOWN_DIFFERENCES}"
        )),
        Some(listed) if percent <= listed + KNOWN_SLACK_PERCENT => Ok(()),
        Some(listed) => Err(format!("over its known {listed:.2} % by more than {KNOWN_SLACK_PERCENT:.2} points")),
    }
}

/// The known differences: case name and listed share of differing pixels, in percent. Lines are `CASE PERCENT # reason`;
/// lines that start with `#` and empty lines are skipped; the reason is required.
fn parse_known(text: &str) -> Result<Vec<(String, f64)>, String> {
    let mut entries = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (entry, reason) = line.split_once('#').unwrap_or((line, ""));
        if reason.trim().is_empty() {
            return Err(format!("{KNOWN_DIFFERENCES} line {}: a reason after `#` is required", number + 1));
        }
        let fields: Vec<&str> = entry.split_whitespace().collect();
        let [case, percent] = fields[..] else {
            return Err(format!("{KNOWN_DIFFERENCES} line {}: expected `CASE PERCENT # reason`", number + 1));
        };
        let percent: f64 = percent
            .parse()
            .map_err(|_| format!("{KNOWN_DIFFERENCES} line {}: `{percent}` is not a percentage", number + 1))?;
        entries.push((case.to_string(), percent));
    }
    Ok(entries)
}

/// Compares the pixels of two PNG files; an error when a file does not decode or the sizes differ.
fn png_difference(cpu: &[u8], gpu: &[u8]) -> Result<PngDifference, String> {
    let cpu = kachel_render::Pixmap::decode_png(cpu).map_err(|e| format!("the CPU PNG does not decode: {e}"))?;
    let gpu = kachel_render::Pixmap::decode_png(gpu).map_err(|e| format!("the GPU PNG does not decode: {e}"))?;
    if (cpu.width(), cpu.height()) != (gpu.width(), gpu.height()) {
        return Err(format!(
            "the sizes differ: CPU {}x{}, GPU {}x{}",
            cpu.width(),
            cpu.height(),
            gpu.width(),
            gpu.height()
        ));
    }
    let width = cpu.width() as usize;
    let mut difference = PngDifference { pixels: 0, differing: 0, max_channel: 0, first: None };
    let (cpu_px, gpu_px) = (cpu.data().as_chunks::<4>().0, gpu.data().as_chunks::<4>().0);
    for (index, (a, b)) in cpu_px.iter().zip(gpu_px).enumerate() {
        let channel = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        difference.pixels += 1;
        difference.max_channel = difference.max_channel.max(channel);
        if channel > CHANNEL_TOLERANCE {
            difference.differing += 1;
            if difference.first.is_none() {
                let px = |s: &[u8]| -> [u8; 4] { s.try_into().expect("four bytes of a pixel") };
                difference.first = Some(((index % width) as u32, (index / width) as u32, px(a), px(b)));
            }
        }
    }
    Ok(difference)
}

/// The GPU cross-check and determinism check of a case with PNG artifacts (ADR 0060, M4-10). `cpu` is the CPU run of
/// the case, whose artifacts are on disk now. The case runs twice on lavapipe (`icd`) with `KACHEL_RENDERER=gpu`:
/// each GPU PNG must match its CPU PNG within the tolerance, every other artifact and stdout, stderr and exit must be
/// identical, and the two GPU runs must be byte-identical. The CPU artifacts are written back afterwards, so that the
/// expected files still compare the CPU output. Returns the problems, one line each.
fn gpu_differences(case: &Path, names: &[String], cpu: &Actual, icd: &str, known: Option<f64>) -> Vec<String> {
    let extra = [("KACHEL_RENDERER".to_string(), "gpu".to_string()), ("VK_ICD_FILENAMES".to_string(), icd.to_string())];
    let read_all = || -> Vec<Option<Vec<u8>>> { names.iter().map(|name| fs::read(case.join(name)).ok()).collect() };
    let cpu_files = read_all();
    let first = run_case(case, None, &extra);
    let first_files = read_all();
    // The second run only produces the second set of files: its output is compared through them.
    run_case(case, None, &extra);
    let second_files = read_all();
    for (name, bytes) in names.iter().zip(&cpu_files) {
        if let Some(bytes) = bytes {
            fs::write(case.join(name), bytes).expect("the CPU artifact is written back");
        }
    }

    let mut problems = Vec::new();
    compare(&mut problems, "stdout (GPU)", &cpu.stdout, &first.stdout);
    compare(&mut problems, "stderr (GPU)", &cpu.stderr, &first.stderr);
    if cpu.exit != first.exit {
        problems.push(format!("  exit (GPU): CPU {}, GPU {}", cpu.exit, first.exit));
    }
    for (i, name) in names.iter().enumerate() {
        let (Some(cpu_bytes), Some(gpu_bytes)) = (&cpu_files[i], &first_files[i]) else {
            problems.push(format!("  {name}: missing on the CPU or the GPU side"));
            continue;
        };
        if name.ends_with(".png") {
            match png_difference(cpu_bytes, gpu_bytes) {
                Err(e) => problems.push(format!("  {name}: {e}")),
                Ok(diff) => {
                    if let Err(why) = known_verdict(diff.percent(), known) {
                        let first = match diff.first {
                            Some((x, y, cpu_px, gpu_px)) => {
                                format!("first differing pixel ({x}, {y}): CPU {cpu_px:?}, GPU {gpu_px:?}")
                            }
                            None => "no differing pixel".to_string(),
                        };
                        problems.push(format!(
                            "  {name}: {} of {} pixels differ ({:.2} %): {why}, max channel difference {}, {first}",
                            diff.differing,
                            diff.pixels,
                            diff.percent(),
                            diff.max_channel
                        ));
                    }
                }
            }
        } else if cpu_bytes != gpu_bytes {
            problems.push(format!("  {name} differs from the CPU run (byte for byte)"));
        }
        if first_files[i] != second_files[i] {
            problems.push(format!("  {name}: the two GPU runs differ (determinism, ADR 0060)"));
        }
    }
    problems
}

fn read_expected(dir: &Path, name: &str, default: &str) -> String {
    match fs::read_to_string(dir.join(name)) {
        Ok(text) => normalize(&text),
        Err(_) => default.to_string(),
    }
}

/// Appends a description of the differences between `expected` and `actual` to `problems`.
fn compare(problems: &mut Vec<String>, channel: &str, expected: &str, actual: &str) {
    if expected == actual {
        return;
    }
    problems.push(format!("  {channel} differs:"));
    let exp_lines: Vec<&str> = expected.lines().collect();
    let act_lines: Vec<&str> = actual.lines().collect();
    for i in 0..exp_lines.len().max(act_lines.len()) {
        let exp = exp_lines.get(i);
        let act = act_lines.get(i);
        if exp != act {
            if let Some(line) = exp {
                problems.push(format!("    -{line}"));
            }
            if let Some(line) = act {
                problems.push(format!("    +{line}"));
            }
        }
    }
}

/// The files a case compares byte for byte: the names in its `artifacts` file (one per line, such as `out.png`), with
/// the contents they have before the command runs. A missing file has `None`. With `UPDATE_GOLDEN=1` the command
/// writes them, which blesses them.
fn read_artifacts(dir: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    let Ok(names) = fs::read_to_string(dir.join("artifacts")) else {
        return Vec::new();
    };
    names
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| (name.to_string(), fs::read(dir.join(name)).ok()))
        .collect()
}

/// Whether blessing writes an `exit` file: when the case has one already, or when the exit code is not 0. A missing `exit`
/// file means exit code 0 (`compare`), so a case that exits 0 without the file keeps having none.
fn exit_file_wanted(has_file: bool, exit: &str) -> bool {
    has_file || exit.trim() != "0"
}

fn write_expected(dir: &Path, actual: &Actual) {
    if !actual.stdout.is_empty() || dir.join("stdout").exists() {
        fs::write(dir.join("stdout"), &actual.stdout).expect("write stdout");
    }
    if !actual.stderr.is_empty() || dir.join("stderr").exists() {
        fs::write(dir.join("stderr"), &actual.stderr).expect("write stderr");
    }
    if exit_file_wanted(dir.join("exit").exists(), &actual.exit) {
        fs::write(dir.join("exit"), format!("{}\n", actual.exit)).expect("write exit");
    }
}

#[cfg(test)]
mod tests {
    use super::{exit_file_wanted, known_verdict, parse_known, parse_step, png_difference, step_failed, step_mismatch};

    /// An opaque PNG of `width` x `height` pixels; pixel `i` (row-major) is `pixel(i)`.
    fn png(width: u32, height: u32, pixel: impl Fn(usize) -> [u8; 4]) -> Vec<u8> {
        let mut pixmap = kachel_render::Pixmap::new(width, height).expect("a pixmap");
        for (i, px) in pixmap.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px.copy_from_slice(&pixel(i));
        }
        pixmap.encode_png().expect("the pixmap encodes")
    }

    /// Two identical PNGs differ in no pixel.
    #[test]
    fn identical_pngs_have_no_differing_pixel() {
        let a = png(4, 4, |_| [10, 20, 30, 255]);
        let diff = png_difference(&a, &a).expect("both decode");
        assert_eq!((diff.pixels, diff.differing, diff.max_channel), (16, 0, 0));
        assert_eq!(diff.first, None);
        assert!(known_verdict(diff.percent(), None).is_ok());
    }

    /// A channel that differs by 48 is within the tolerance; by 49 the pixel differs and is named as the first one.
    #[test]
    fn a_channel_difference_of_more_than_48_makes_a_pixel_differ() {
        let cpu = png(4, 4, |_| [10, 10, 10, 255]);
        let within = png(4, 4, |i| if i == 5 { [58, 10, 10, 255] } else { [10, 10, 10, 255] });
        let diff = png_difference(&cpu, &within).expect("both decode");
        assert_eq!((diff.differing, diff.max_channel), (0, 48));

        let beyond = png(4, 4, |i| if i == 5 { [59, 10, 10, 255] } else { [10, 10, 10, 255] });
        let diff = png_difference(&cpu, &beyond).expect("both decode");
        assert_eq!((diff.differing, diff.max_channel), (1, 49));
        assert_eq!(diff.first, Some((1, 1, [10, 10, 10, 255], [59, 10, 10, 255])));
        assert!(known_verdict(diff.percent(), None).is_err(), "1 of 16 pixels is far above 1 %");
    }

    /// The share of differing pixels may be 1 %: 2 of 200 pixels pass, 3 of 200 do not.
    #[test]
    fn one_percent_of_the_pixels_may_differ() {
        let cpu = png(20, 10, |_| [0, 0, 0, 255]);
        let two = png(20, 10, |i| if i < 2 { [200, 0, 0, 255] } else { [0, 0, 0, 255] });
        assert!(known_verdict(png_difference(&cpu, &two).expect("both decode").percent(), None).is_ok());
        let three = png(20, 10, |i| if i < 3 { [200, 0, 0, 255] } else { [0, 0, 0, 255] });
        assert!(known_verdict(png_difference(&cpu, &three).expect("both decode").percent(), None).is_err());
    }

    /// PNGs of different sizes are an error, not a comparison.
    #[test]
    fn different_sizes_are_an_error() {
        let a = png(4, 4, |_| [0, 0, 0, 255]);
        let b = png(4, 5, |_| [0, 0, 0, 255]);
        let error = png_difference(&a, &b).expect_err("the sizes differ");
        assert!(error.contains("the sizes differ"), "{error}");
    }

    /// A listed case may exceed its share by 0.10 points at most; an unlisted one keeps the 1.0 % limit; a listed case
    /// that passes the limit is stale.
    #[test]
    fn a_known_difference_passes_up_to_its_share_plus_the_slack_and_goes_stale_under_the_limit() {
        assert!(known_verdict(1.0, None).is_ok());
        assert!(known_verdict(1.01, None).is_err(), "unlisted: over the limit");
        assert!(known_verdict(2.30, Some(2.20)).is_ok(), "within the 0.10 slack");
        assert!(known_verdict(2.31, Some(2.20)).is_err(), "beyond the slack");
        let stale = known_verdict(0.5, Some(1.40)).expect_err("a listed case under the limit is stale");
        assert!(stale.starts_with("stale:"), "{stale}");
    }

    /// The list: `CASE PERCENT # reason`, comments and empty lines skipped, the reason required, the percent a number.
    #[test]
    fn the_known_list_is_parsed_with_its_reasons() {
        let text = "# header\n\nrender/style_radius 1.40  # cpu corners are quadratic\n";
        assert_eq!(parse_known(text), Ok(vec![("render/style_radius".to_string(), 1.40)]));
        assert!(parse_known("render/x 1.0\n").is_err(), "a reason is required");
        assert!(parse_known("render/x many  # reason\n").is_err(), "the percent is a number");
        assert!(parse_known("render/x  # reason\n").is_err(), "the percent is missing");
    }

    /// A `!` prefix marks a step that is expected to fail; the harness runs the command without it.
    #[test]
    fn a_bang_prefix_marks_an_expected_failure() {
        assert_eq!(parse_step("inspect --socket {socket} tree"), (false, "inspect --socket {socket} tree"));
        assert_eq!(
            parse_step("  ! inspect --socket {socket} time.advance ms=10  "),
            (true, "inspect --socket {socket} time.advance ms=10")
        );
    }

    /// A step fails on a non-zero exit or on an `error[` line of either stream, and only then.
    #[test]
    fn a_step_fails_on_exit_or_on_an_error_line() {
        assert!(!step_failed(true, "tree\n"));
        assert!(step_failed(false, "no node\n"));
        assert!(step_failed(true, "error[E0025]: no node at `0/9`\n"));
    }

    /// A step without `!` must succeed; a step with `!` must fail. Both other combinations are a mismatch.
    #[test]
    fn a_step_must_fail_exactly_when_it_is_marked() {
        assert!(!step_mismatch(false, false));
        assert!(!step_mismatch(true, true));
        assert!(step_mismatch(false, true));
        assert!(step_mismatch(true, false));
    }

    /// Blessing writes `exit` only where a case has one or the code is not 0; a case without the file and exit 0 stays so.
    #[test]
    fn exit_file_is_written_only_when_it_exists_or_the_code_is_not_zero() {
        assert!(!exit_file_wanted(false, "0"));
        assert!(!exit_file_wanted(false, "0\n"));
        assert!(exit_file_wanted(true, "0"));
        assert!(exit_file_wanted(false, "1"));
        assert!(exit_file_wanted(false, "70"));
        assert!(exit_file_wanted(true, "2"));
    }
}

/// Whether a case takes part in the interpreter pass: it runs `run`, `test` or `render`, it has no `steps` file, it names no
/// backend itself (the cases that test the JIT's own diagnostics), and it has no `env` file (the cases that set the JIT's
/// test-only fault switch, which would make the JIT differ on purpose).
fn has_interp_pass(dir: &Path) -> bool {
    let Ok(cmd) = fs::read_to_string(dir.join("cmd")) else {
        return false;
    };
    matches!(cmd.split_whitespace().next(), Some("run" | "test" | "render"))
        && !dir.join("steps").exists()
        && !dir.join("env").exists()
        && !cmd.split_whitespace().any(|word| word.starts_with("--backend"))
}

/// The artifacts (`read_artifacts`) that differ from the files now in the case directory, byte for byte.
fn artifact_differences(case: &Path, artifacts: &[(String, Option<Vec<u8>>)]) -> Vec<String> {
    artifacts
        .iter()
        .filter(|(file, expected)| fs::read(case.join(file)).ok() != *expected)
        .map(|(file, _)| format!("  artifact {file} differs (byte for byte)"))
        .collect()
}

/// The W0011 lines (text or JSON) of an expected stderr are the fallback of the JIT (ADR 0059), which the interpreter does not print.
fn without_fallback_warnings(text: &str) -> String {
    text.lines().filter(|line| !line.contains("W0011")).map(|line| format!("{line}\n")).collect()
}

/// The differences of a result from the expected stdout, stderr and exit code of a case (artifacts are not compared).
/// `interp` compares with the expected stderr of the interpreter, which has no fallback warnings.
fn differences(case: &Path, actual: &Actual, interp: bool) -> Vec<String> {
    let mut problems = actual.step_problems.clone();
    let mut expected_stderr = read_expected(case, "stderr", "");
    if interp {
        expected_stderr = without_fallback_warnings(&expected_stderr);
    }
    compare(&mut problems, "stdout", &read_expected(case, "stdout", ""), &normalize(&actual.stdout));
    compare(&mut problems, "stderr", &expected_stderr, &normalize(&actual.stderr));
    let expected_exit = read_expected(case, "exit", "0");
    if expected_exit.trim() != actual.exit {
        problems.push(format!("  exit: expected {}, got {}", expected_exit.trim(), actual.exit));
    }
    problems
}

#[test]
fn golden_cases() {
    let mut cases = Vec::new();
    collect_cases(Path::new(GOLDEN_ROOT), &mut cases);
    assert!(!cases.is_empty(), "no golden cases found under {GOLDEN_ROOT}");

    let update = std::env::var_os("UPDATE_GOLDEN").is_some();
    let names: Vec<String> =
        cases.iter().map(|case| case.strip_prefix(GOLDEN_ROOT).unwrap_or(case).display().to_string()).collect();
    let mut failures = Vec::new();

    // The GPU cross-check runs on lavapipe, the software Vulkan driver of the devshell (ADR 0060, M4-10).
    let icd = std::env::var("KACHEL_LAVAPIPE_ICD").ok();
    if !update && icd.is_none() {
        failures.push(
            "the GPU cross-check needs KACHEL_LAVAPIPE_ICD, the lavapipe ICD file of the devshell: run the suite with \
             `nix develop -c cargo test`"
                .to_string(),
        );
    }
    let known_path = Path::new(GOLDEN_ROOT).join(KNOWN_DIFFERENCES);
    let known: Vec<(String, f64)> = match parse_known(&fs::read_to_string(&known_path).unwrap_or_default()) {
        Ok(entries) => entries,
        Err(e) => {
            failures.push(e);
            Vec::new()
        }
    };
    let known_for = |name: &str| known.iter().find(|(case, _)| case == name).map(|(_, percent)| *percent);
    let mut cross_checked: Vec<&str> = Vec::new();

    for (case, name) in cases.iter().zip(&names) {
        // The expected artifacts are read before the command, which overwrites them.
        let artifacts = read_artifacts(case);
        let actual = run_case(case, None, &[]);
        if update {
            // Blessing takes the output of the default backend; the interpreter pass below never writes.
            write_expected(case, &actual);
        } else {
            let mut problems = artifact_differences(case, &artifacts);
            problems.extend(differences(case, &actual, false));
            if !problems.is_empty() {
                failures.push(format!("case {name}\n{}", problems.join("\n")));
            }

            // A case with PNG artifacts is also drawn on the GPU and compared with its CPU output (M4-10).
            let names: Vec<String> = artifacts.iter().map(|(file, _)| file.clone()).collect();
            let has_png = names.iter().any(|file| file.ends_with(".png"));
            if let (Some(icd), true, "0") = (icd.as_deref(), has_png, actual.exit.trim()) {
                cross_checked.push(name.as_str());
                let problems = gpu_differences(case, &names, &actual, icd, known_for(name));
                if !problems.is_empty() {
                    failures.push(format!(
                        "case {name} differs on the GPU (cross-check, ADR 0060)\n{}",
                        problems.join("\n")
                    ));
                }
            }
        }

        // Blessing does not run the interpreter pass: its command would overwrite the artifacts that were just blessed.
        if !update && has_interp_pass(case) {
            let interp = run_case(case, Some("--backend=interp"), &[]);
            // The artifacts the default run read are the expected ones: the interpreter must write the same bytes.
            let mut problems = artifact_differences(case, &artifacts);
            problems.extend(differences(case, &interp, true));
            if !problems.is_empty() {
                failures.push(format!(
                    "case {name} differs on the interpreter (the oracle; the JIT output is the expected one):\n{}",
                    problems.join("\n")
                ));
            }
        }
    }
    if !update {
        for (case, _) in &known {
            if !names.contains(case) {
                failures.push(format!("{KNOWN_DIFFERENCES} names `{case}`, which is no golden case"));
            } else if !cross_checked.contains(&case.as_str()) {
                failures
                    .push(format!("{KNOWN_DIFFERENCES} lists `{case}`, which is not cross-checked (no PNG artifact)"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} golden case(s) differ (run with UPDATE_GOLDEN=1 to accept):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// A case whose command writes files (`--out` in its `cmd`) and whose expected exit code is 0 must list them in an
/// `artifacts` file: otherwise its PNG and JSON files are never compared (the M4-05 defect).
#[test]
fn cases_that_write_files_list_them_as_artifacts() {
    let mut cases = Vec::new();
    collect_cases(Path::new(GOLDEN_ROOT), &mut cases);
    let mut missing = Vec::new();
    for case in &cases {
        let cmd = fs::read_to_string(case.join("cmd")).unwrap_or_default();
        let writes = cmd.split_whitespace().any(|word| word == "--out" || word.starts_with("--out="));
        let expected_exit = read_expected(case, "exit", "0");
        if writes && expected_exit.trim() == "0" && !case.join("artifacts").is_file() {
            missing.push(case.strip_prefix(GOLDEN_ROOT).unwrap_or(case).display().to_string());
        }
    }
    assert!(
        missing.is_empty(),
        "{} case(s) write files with --out but have no `artifacts` file listing them:\n  {}",
        missing.len(),
        missing.join("\n  ")
    );
}
