//! `kachel bench [--json] [--runs n] [--backend=jit|interp|both] [--compile-only] PATH` (SPEC 11.3, ADR 0056): measures
//! the compile and the runs of each benchmark program at PATH, on each backend. PATH is a program, or a directory of
//! programs: each subdirectory with `.kl` files and a `main` is one benchmark, named by the subdirectory.

use super::*;
use kachel_jit::Compiled;
use serde_json::{json, Value};

/// The runs of each benchmark when `--runs` is not given (ADR 0056, point 2).
const DEFAULT_RUNS: usize = 5;

struct Options {
    json: bool,
    runs: usize,
    compile_only: bool,
    /// One backend, or both in the order jit, interp.
    backends: Vec<Backend>,
    path: String,
}

/// The arguments of `kachel bench`; `None` for a usage error.
fn options(args: &[String]) -> Option<Options> {
    let mut json = false;
    let mut runs = None;
    let mut compile_only = false;
    let mut backend = Backend::Jit;
    let mut paths = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--compile-only" => compile_only = true,
            "--runs" => runs = Some(positive(rest.next()?)?),
            "--backend" => backend = backend_named(rest.next()?)?,
            flag if flag.starts_with("--runs=") => runs = Some(positive(&flag["--runs=".len()..])?),
            flag if flag.starts_with("--backend=") => backend = backend_named(&flag["--backend=".len()..])?,
            flag if flag.starts_with("--") => return None,
            path => paths.push(path),
        }
    }
    let [path] = paths.as_slice() else {
        return None;
    };
    // `--compile-only` runs nothing, so it has no number of runs.
    if compile_only && runs.is_some() {
        return None;
    }
    let backends = match backend {
        Backend::Both => vec![Backend::Jit, Backend::Interp],
        single => vec![single],
    };
    Some(Options {
        json,
        runs: runs.unwrap_or(DEFAULT_RUNS),
        compile_only,
        backends,
        path: path.to_string(),
    })
}

fn positive(text: &str) -> Option<usize> {
    text.parse::<usize>().ok().filter(|n| *n >= 1)
}

fn backend_named(name: &str) -> Option<Backend> {
    match name {
        "jit" => Some(Backend::Jit),
        "interp" => Some(Backend::Interp),
        "both" => Some(Backend::Both),
        _ => None,
    }
}

fn backend_label(backend: Backend) -> &'static str {
    match backend {
        Backend::Jit => "jit",
        Backend::Interp => "interp",
        Backend::Both => "both",
    }
}

/// One benchmark: its name in the output and the path of its program.
struct Bench {
    name: String,
    path: String,
}

/// The benchmarks at `path` (E0001 if it does not exist, E0021 if there is none).
fn benchmarks(path: &str) -> Result<Vec<Bench>, Box<Diagnostic>> {
    let given = Path::new(path);
    if given.is_file() {
        return Ok(vec![Bench {
            name: name_of(given),
            path: path.to_string(),
        }]);
    }
    if !given.is_dir() {
        return Err(Box::new(file_not_found(path)));
    }
    if has_kl_files(given) {
        return Ok(vec![Bench {
            name: name_of(given),
            path: path.to_string(),
        }]);
    }
    let mut subdirs: Vec<PathBuf> = match fs::read_dir(given) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|sub| sub.is_dir() && !sub.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
            .collect(),
        Err(_) => Vec::new(),
    };
    subdirs.sort();
    let found: Vec<Bench> = subdirs
        .into_iter()
        .filter(|sub| has_kl_files(sub) && has_main_or_error(sub))
        .map(|sub| Bench {
            name: name_of(&sub),
            path: sub.display().to_string(),
        })
        .collect();
    if found.is_empty() {
        return Err(Box::new(driver_error("E0021", format!("no benchmark program in `{path}`"), path)));
    }
    Ok(found)
}

/// The name of a benchmark: the file stem of a file, the name of a directory (canonical, so `.` has a name).
fn name_of(path: &Path) -> String {
    let full = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = if full.is_file() { full.file_stem() } else { full.file_name() };
    name.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn has_kl_files(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .any(|entry| entry.file_name().to_string_lossy().ends_with(".kl") && entry.path().is_file())
        })
        .unwrap_or(false)
}

/// Whether the program in `dir` has a `main`, or has errors (so that they are reported when it is measured).
fn has_main_or_error(dir: &Path) -> bool {
    let path = dir.display().to_string();
    on_stack(BIG_STACK, move || match analyze(&[arg_of(&path)]) {
        Err(_) => true,
        Ok(mut analysis) => {
            let diagnostics = std::mem::take(&mut analysis.diagnostics);
            if diagnostics.iter().any(|d| d.severity == Severity::Error) {
                return true;
            }
            lower(&analysis).main.is_some()
        }
    })
}

fn arg_of(path: &str) -> Arg {
    Arg {
        display: path.to_string(),
        path: PathBuf::from(path),
    }
}

/// What one backend measured of one benchmark.
struct Measured {
    /// From the analysis of the source to the code ready to run, in milliseconds.
    compile_ms: f64,
    /// The runs that finished.
    runs: usize,
    /// The time of each run that finished, in milliseconds; empty with `--compile-only`.
    times: Vec<f64>,
    /// The panic of a run; a program that panics has no times.
    panic: Option<Panic>,
}

/// Measures `path` on `backend`, on a thread with the stack of the backend's runs (`render_stack`). Diagnostics stop the
/// measurement: a program with errors, without a `main`, or with a shell (a shell needs `--compile-only`), or that the JIT
/// refuses (E0017).
fn measure(path: String, backend: Backend, runs: usize, compile_only: bool) -> Result<Measured, Vec<Diagnostic>> {
    on_stack(render_stack(backend), move || measure_here(&path, backend, runs, compile_only))
}

fn measure_here(path: &str, backend: Backend, runs: usize, compile_only: bool) -> Result<Measured, Vec<Diagnostic>> {
    let started = Instant::now();
    let mut analysis = analyze(&[arg_of(path)]).map_err(|e| vec![driver_error("E0001", e.to_string(), path)])?;
    let (errors, _warnings): (Vec<Diagnostic>, Vec<Diagnostic>) = std::mem::take(&mut analysis.diagnostics)
        .into_iter()
        .partition(|d| d.severity == Severity::Error);
    if !errors.is_empty() {
        return Err(errors);
    }
    let program = lower(&analysis);
    let Some(main) = program.main else {
        return Err(vec![missing_main(path)]);
    };
    if !program.components.is_empty() && !compile_only {
        let message = "`kachel bench` does not run a program with a shell; use `--compile-only` to measure its compile".to_string();
        return Err(vec![driver_error("E0010", message, path)]);
    }
    // The JIT compiles what `main` reaches; a shell is compiled as a session, with its component entries (as `run` does).
    let compiled = match backend {
        Backend::Jit => {
            let entries: Vec<FnId> = std::iter::once(main).chain(component_entries(&program)).collect();
            let mono = kachel_ir::monomorphize(&program, &entries);
            let result = if program.components.is_empty() {
                Compiled::compile(&mono)
            } else {
                Compiled::compile_session(&mono)
            };
            Some(result.map_err(|unsupported| vec![jit_unsupported(unsupported)])?)
        }
        Backend::Interp | Backend::Both => None,
    };
    let compile_ms = started.elapsed().as_secs_f64() * 1000.0;

    let mut measured = Measured {
        compile_ms,
        runs: 0,
        times: Vec::new(),
        panic: None,
    };
    if compile_only {
        return Ok(measured);
    }
    // The output of the first run is the checksum; every later run must print the same (the programs print one line).
    let mut first = Vec::new();
    for index in 0..runs {
        let mut out = Vec::new();
        let begin = Instant::now();
        let outcome = match &compiled {
            Some(compiled) => compiled.run(main, &mut out),
            None => kachel_ir::run(&program, main, &mut out),
        };
        let elapsed = begin.elapsed().as_secs_f64() * 1000.0;
        if let Err(panic) = outcome {
            measured.panic = Some(panic);
            break;
        }
        if index == 0 {
            first = out;
        } else if out != first {
            let message = format!("run {} of `{path}` printed other output than run 1", index + 1);
            return Err(vec![driver_error("E0010", message, path)]);
        }
        measured.runs += 1;
        measured.times.push(elapsed);
    }
    Ok(measured)
}

/// The minimum and the median of the times (the median of an even count is the mean of the two middle ones).
fn min_and_median(times: &[f64]) -> (f64, f64) {
    let mut sorted = times.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let median = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    };
    (sorted[0], median)
}

struct Row {
    name: String,
    backend: Backend,
    measured: Measured,
}

/// One entry of `benches` (SPEC 11.3). `run_ms` is null without times; a panic adds its `panic` object.
fn json_entry(row: &Row) -> Value {
    let measured = &row.measured;
    let mut entry = json!({
        "name": row.name,
        "backend": backend_label(row.backend),
        "runs": measured.runs,
        "compile_ms": measured.compile_ms,
    });
    entry["run_ms"] = if measured.panic.is_some() || measured.times.is_empty() {
        Value::Null
    } else {
        let (min, median) = min_and_median(&measured.times);
        json!({"min": min, "median": median})
    };
    if let Some(panic) = &measured.panic {
        entry["panic"] = json!({
            "code": panic.code,
            "message": panic.message,
            "file": panic.file,
            "line": panic.span.start.line,
        });
    }
    entry
}

fn show(rows: &[Row], json: bool) -> ExitCode {
    let panicked = rows.iter().any(|row| row.measured.panic.is_some());
    if json {
        let benches: Vec<Value> = rows.iter().map(json_entry).collect();
        println!("{}", json!({ "benches": benches }));
    } else {
        println!(
            "{:<16} {:<7} {:>12} {:>12} {:>12} {:>5}",
            "name", "backend", "compile ms", "run min ms", "run med ms", "runs"
        );
        for row in rows {
            let measured = &row.measured;
            let (min, median) = if measured.times.is_empty() {
                ("-".to_string(), "-".to_string())
            } else {
                let (min, median) = min_and_median(&measured.times);
                (format!("{min:.3}"), format!("{median:.3}"))
            };
            println!(
                "{:<16} {:<7} {:>12.3} {:>12} {:>12} {:>5}",
                row.name,
                backend_label(row.backend),
                measured.compile_ms,
                min,
                median,
                measured.runs
            );
            if let Some(panic) = &measured.panic {
                print_panic(panic, false);
            }
        }
    }
    if panicked {
        ExitCode::from(101)
    } else {
        ExitCode::SUCCESS
    }
}

/// Prints the diagnostics that stop the command (exit code 1).
fn refuse(diagnostics: Vec<Diagnostic>, json: bool) -> ExitCode {
    let report = Report {
        diagnostics,
        files_checked: 0,
    };
    print_report(&report, json);
    ExitCode::from(1)
}

/// `kachel bench`: one row per benchmark and backend, in the order of the benchmarks.
pub fn bench_command(args: &[String]) -> ExitCode {
    let Some(options) = options(args) else {
        return usage_error();
    };
    let benches = match benchmarks(&options.path) {
        Ok(benches) => benches,
        Err(diagnostic) => return refuse(vec![*diagnostic], options.json),
    };
    let mut rows = Vec::new();
    for bench in &benches {
        for &backend in &options.backends {
            match measure(bench.path.clone(), backend, options.runs, options.compile_only) {
                Ok(measured) => rows.push(Row {
                    name: bench.name.clone(),
                    backend,
                    measured,
                }),
                Err(diagnostics) => return refuse(diagnostics, options.json),
            }
        }
    }
    show(&rows, options.json)
}
