//! The command line of `kachel` (SPEC 11.6): clap parses every command and its arguments. A command line clap refuses
//! is E0024 with exit code 2, and clap's own text names the argument (with a suggestion for a mistyped one). Help and
//! version go to stdout with exit code 0. The main function checks the leak (ADR 0054) after the command, so nothing
//! here exits the process itself.

use crate::Backend;
use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum, ValueHint};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "kachel",
    version,
    about = "The Kachel command line",
    subcommand_required = true,
    args_override_self = true
)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Analyses the files or project directories at PATH and prints the diagnostics.
    Check(CheckArgs),
    /// Analyses PATH, then runs `main` of its package on the event loop.
    Run(RunArgs),
    /// Renders one component of PATH to a PNG file.
    Render(RenderArgs),
    /// Runs the tests of the package at PATH (or of the project directory).
    Test(TestArgs),
    /// Writes the inferred signature into every function at PATH that has none.
    Annotate(AnnotateArgs),
    /// Formats the source files at PATH: indentation, spacing and blank lines. The line breaks stay.
    Fmt(FmtArgs),
    /// Prints one compiler stage of PATH.
    Dump(DumpArgs),
    /// Measures the compile and the runs of the benchmark programs at PATH.
    Bench(BenchArgs),
    /// Prints the text of a diagnostic code.
    Explain(ExplainArgs),
    /// Answers a question about the symbols of a project: types, definitions, references.
    Query(QueryArgs),
    /// Lists the documentation, or shows one package or guide: `doc [PKG[.NAME]]`, `doc guides`, `doc guide NAME`.
    Doc(DocArgs),
    /// Calls a method of a running shell's inspector and prints its answer.
    Inspect(InspectArgs),
    /// Runs a function that a running shell offers with `calls.offer`, or lists them with `--list`.
    Call(CallArgs),
    /// Serves the inspector to an agent over MCP, on stdin and stdout.
    Mcp(McpArgs),
    /// Serves the language protocol (LSP) to an editor, on stdin and stdout (ADR 0086).
    Lsp(LspArgs),
    /// Makes a Kachel package from the description of a D-Bus interface, from an XML file or from a service (ADR 0102).
    Dbus(DbusArgs),
    /// Prints the shell completions of `kachel` for bash, zsh or fish.
    Completions(CompletionsArgs),
    /// Runs the session lock (ADR 0117, #307). Until the display lock is built only `--headless` with `--fake lock=FILE` runs.
    Lock(LockArgs),
}

/// `kachel lock [--headless] [--json] [--backend B] [--fake SERVICE=FILE]... [--fake-log FILE] [--inspect-socket PATH]`: the
/// session lock. It has no program: the lock screen is the fallback of the binary. Headless, `--fake lock=FILE` gives the password;
/// on a display the password is checked by PAM, and a refused lock (E0519, E0520) locks nothing.
#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct LockArgs {
    /// Prints the diagnostics as JSON.
    #[arg(long)]
    pub json: bool,
    /// The execution backend: the JIT by default, or the interpreter.
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,
    /// Runs the lock offscreen, with no display and no PAM: it needs `--fake lock=FILE`. Without it the session of the display is locked.
    #[arg(long)]
    pub headless: bool,
    /// Answers the service SERVICE with the fake of FILE (repeatable): `lock` is the accepted password, `niri` the outputs.
    #[arg(long = "fake", value_name = "SERVICE=FILE")]
    pub fake: Vec<String>,
    /// Writes the calls of the fakes to FILE.
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub fake_log: Option<String>,
    /// Serves the inspector on this socket.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub inspect_socket: Option<String>,
    /// Internal: the child of the lock on a display, started by its parent (ADR 0117, #309). Not in the help.
    #[arg(long, hide = true, value_name = "MODE", value_parser = ["program", "fallback"])]
    pub child: Option<String>,
    /// The program that shows the lock screen: a directory or a file, as `kachel run` takes it. Without it the built-in fallback is shown.
    #[arg(value_name = "PATH", value_hint = ValueHint::AnyPath)]
    pub path: Option<String>,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct DbusArgs {
    /// Prints the diagnostics as JSON.
    #[arg(long)]
    pub json: bool,
    /// The interface to make, when the description has more than one (the standard `org.freedesktop.DBus.*` are left out).
    #[arg(long, value_name = "NAME")]
    pub interface: Option<String>,
    /// Asks the service NAME for its description on the session bus, instead of reading a file.
    #[arg(long, value_name = "NAME", conflicts_with = "file")]
    pub service: Option<String>,
    /// The object of `--service`, such as `/org/mpris/MediaPlayer2`.
    #[arg(long, value_name = "PATH", requires = "service")]
    pub path: Option<String>,
    /// With `--service`: asks the system bus instead of the session bus.
    #[arg(long, requires = "service")]
    pub system: bool,
    /// Writes the package to FILE, over an old one; without it the package is printed.
    #[arg(long, value_name = "FILE.kl", value_hint = ValueHint::FilePath)]
    pub out: Option<String>,
    /// Makes the serving side of the interface instead of the client side: the handlers of its methods, its properties
    /// and its signals, for `dbus.serve`.
    #[arg(long)]
    pub serve: bool,
    /// The XML description of the interface (introspection data).
    #[arg(value_name = "FILE.xml", value_hint = ValueHint::FilePath, conflicts_with = "service")]
    pub file: Option<String>,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct CheckArgs {
    /// Prints the report as JSON.
    #[arg(long)]
    pub json: bool,
    /// The files or project directories to check.
    #[arg(required = true, value_name = "PATH", value_hint = ValueHint::AnyPath)]
    pub paths: Vec<String>,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct RunArgs {
    /// Prints the diagnostics as JSON.
    #[arg(long)]
    pub json: bool,
    /// The execution backend: the JIT by default, the interpreter, or both compared.
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,
    /// Runs the surfaces offscreen, with no display.
    #[arg(long)]
    pub headless: bool,
    /// With `--headless`: writes the surfaces to DIR when the run ends.
    #[arg(long, value_name = "DIR", value_hint = ValueHint::DirPath)]
    pub snapshot: Option<String>,
    /// Serves the inspector on this socket.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub inspect_socket: Option<String>,
    /// Does not reload the program when its files change.
    #[arg(long)]
    pub no_reload: bool,
    /// Answers the service SERVICE with the fake of FILE, or `fs` with DIR (repeatable).
    #[arg(long = "fake", value_name = "SERVICE=FILE")]
    pub fake: Vec<String>,
    /// Writes the calls of the fakes to FILE.
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub fake_log: Option<String>,
    /// Connects the service SERVICE to the real one (repeatable: `dbus` is the session and system buses, `audio` is PipeWire, `brightness` is the backlight, `nightlight` is the gamma of the displays).
    #[arg(long = "real", value_name = "SERVICE")]
    pub real: Vec<String>,
    /// The program to run.
    #[arg(value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub path: String,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct RenderArgs {
    /// Prints the report as JSON.
    #[arg(long)]
    pub json: bool,
    /// The execution backend: the JIT by default, the interpreter, or both compared.
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,
    /// The component to render.
    #[arg(long, value_name = "NAME")]
    pub component: String,
    /// The props of the component, as JSON.
    #[arg(long, value_name = "JSON", default_value = "{}", allow_hyphen_values = true)]
    pub props: String,
    /// The state of an instance or package (`theme.dark=false`, `main.count=3`), as PATH.NAME=JSON (repeatable).
    #[arg(long, value_name = "PATH.NAME=JSON", value_parser = state_argument)]
    pub state: Vec<String>,
    /// The size of the surface, as WxH.
    #[arg(long, value_name = "WxH", value_parser = size_argument)]
    pub size: (u32, u32),
    /// The PNG file to write.
    #[arg(long, value_name = "FILE.png", value_hint = ValueHint::FilePath)]
    pub out: String,
    /// The scale of the surface (a positive number).
    #[arg(long, value_name = "N", value_parser = scale_argument)]
    pub scale: Option<f32>,
    /// The background colour, as #RRGGBB or #RRGGBBAA.
    #[arg(long, value_name = "COLOR", value_parser = color_argument)]
    pub background: Option<[u8; 4]>,
    /// Answers the service SERVICE with the fake of FILE, or `fs` with DIR (repeatable).
    #[arg(long = "fake", value_name = "SERVICE=FILE")]
    pub fake: Vec<String>,
    /// Writes the calls of the fakes to FILE.
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub fake_log: Option<String>,
    /// Connects the service SERVICE to the real one (repeatable: `dbus` is the session and system buses, `audio` is PipeWire, `brightness` is the backlight, `nightlight` is the gamma of the displays).
    #[arg(long = "real", value_name = "SERVICE")]
    pub real: Vec<String>,
    /// Advances the fake clock by MS milliseconds before the picture.
    #[arg(long, value_name = "MS", value_parser = milliseconds_argument)]
    pub advance: Option<i64>,
    /// Advances the fake clock to DURATION before the picture, such as `150ms` or `2s`.
    #[arg(long, value_name = "DURATION")]
    pub at: Option<String>,
    /// Lets the animations settle before the picture.
    #[arg(long)]
    pub settle: bool,
    /// The file that holds the component.
    #[arg(value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub path: String,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct TestArgs {
    /// Prints the results as JSON.
    #[arg(long)]
    pub json: bool,
    /// The execution backend: the JIT by default, the interpreter, or both compared.
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,
    /// Runs only the tests whose name contains TEXT.
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
    pub filter: Option<String>,
    /// The file or project directory to test (the current directory by default).
    #[arg(value_name = "PATH", value_hint = ValueHint::AnyPath)]
    pub path: Option<String>,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct FmtArgs {
    /// Changes nothing and names the files that are not formatted (exit code 3 if there is one).
    #[arg(long)]
    pub check: bool,
    /// Prints the result as JSON.
    #[arg(long)]
    pub json: bool,
    /// The file or directory to format.
    #[arg(value_name = "PATH", value_hint = ValueHint::AnyPath)]
    pub path: String,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct AnnotateArgs {
    /// Only the functions marked `pub`.
    #[arg(long = "pub")]
    pub pub_only: bool,
    /// Prints what would change and writes nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Prints the result as JSON.
    #[arg(long)]
    pub json: bool,
    /// The file or project directory to annotate.
    #[arg(value_name = "PATH", value_hint = ValueHint::AnyPath)]
    pub path: String,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct DumpArgs {
    /// The compiler stage to print: `clif`, `mono` or `low`.
    #[arg(long, value_name = "STAGE")]
    pub stage: Option<String>,
    /// Prints only the function NAME.
    #[arg(long, value_name = "NAME")]
    pub function: Option<String>,
    /// Prints the stage as JSON.
    #[arg(long)]
    pub json: bool,
    /// The file to dump.
    #[arg(value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub path: String,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct BenchArgs {
    /// Prints the measurements as JSON.
    #[arg(long)]
    pub json: bool,
    /// The number of timed runs of each benchmark (at least 1).
    #[arg(long, value_name = "N", value_parser = runs_argument)]
    pub runs: Option<usize>,
    /// The execution backend to measure: the JIT by default, the interpreter, or both.
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,
    /// Measures the compile only: runs nothing.
    #[arg(long)]
    pub compile_only: bool,
    /// A benchmark program, or a directory of benchmark programs.
    #[arg(value_name = "PATH", value_hint = ValueHint::AnyPath)]
    pub path: String,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct ExplainArgs {
    /// The diagnostic code, such as E0010.
    #[arg(value_name = "CODE")]
    pub code: String,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct QueryArgs {
    /// Prints the answer as JSON.
    #[arg(long, global = true)]
    pub json: bool,
    /// The project directory to analyse (the current directory by default).
    #[arg(long, global = true, value_name = "DIR", default_value = ".", value_hint = ValueHint::DirPath)]
    pub root: String,
    #[command(subcommand)]
    pub question: Question,
}

#[derive(Subcommand)]
pub enum Question {
    /// The type of the expression at FILE:LINE:COL.
    #[command(name = "type-at")]
    TypeAt {
        /// The position, as FILE:LINE:COL.
        #[arg(value_name = "FILE:LINE:COL", value_hint = ValueHint::FilePath)]
        position: String,
    },
    /// The definitions of the name at FILE:LINE:COL.
    Defs {
        /// The position, as FILE:LINE:COL.
        #[arg(value_name = "FILE:LINE:COL", value_hint = ValueHint::FilePath)]
        position: String,
    },
    /// The references of the name at FILE:LINE:COL.
    Refs {
        /// The position, as FILE:LINE:COL.
        #[arg(value_name = "FILE:LINE:COL", value_hint = ValueHint::FilePath)]
        position: String,
    },
    /// The names that can stand at FILE:LINE:COL.
    Complete {
        /// The position, as FILE:LINE:COL.
        #[arg(value_name = "FILE:LINE:COL", value_hint = ValueHint::FilePath)]
        position: String,
    },
    /// The edits that rename the name at FILE:LINE:COL in the whole project. No file is changed.
    Rename {
        /// The position, as FILE:LINE:COL.
        #[arg(value_name = "FILE:LINE:COL", value_hint = ValueHint::FilePath)]
        position: String,
        /// The new name.
        #[arg(value_name = "NAME", allow_hyphen_values = true)]
        name: String,
    },
    /// The symbols of the file PATH.
    Symbols {
        /// The file to list.
        #[arg(value_name = "PATH", value_hint = ValueHint::FilePath)]
        path: String,
    },
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct DocArgs {
    /// Prints the text as JSON.
    #[arg(long)]
    pub json: bool,
    /// What to show: nothing (the list), a package or `PKG.NAME`, `guides`, or `guide NAME`.
    #[arg(value_name = "PKG[.NAME] | guides | guide NAME")]
    pub operands: Vec<String>,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct InspectArgs {
    /// Prints the answer as JSON.
    #[arg(long)]
    pub json: bool,
    /// The socket of the shell's inspector (wins over `--pid`).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub socket: Option<PathBuf>,
    /// The process id of the shell; its socket is found by the id.
    #[arg(long, value_name = "PID", value_parser = pid_argument)]
    pub pid: Option<u32>,
    /// Writes the PNG of a screenshot or a film strip (`record`) to FILE.
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub out: Option<PathBuf>,
    /// The method, once, and the parameters as key=value, in any order.
    #[arg(value_name = "METHOD key=value")]
    pub words: Vec<String>,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct CallArgs {
    /// Prints the answer as JSON: `{"result": VALUE}`, or `{"error": {"code", "message"}}` (ADR 0111).
    #[arg(long)]
    pub json: bool,
    /// Lists the functions the shell offers, one line each; with `--json` the answer of `call.list`.
    #[arg(long)]
    pub list: bool,
    /// The shell whose program is at PATH, or whose project is the directory PATH (as `kachel run` reads it).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::AnyPath, conflicts_with_all = ["pid", "socket"])]
    pub shell: Option<PathBuf>,
    /// The process id of the shell; its socket is found by the id.
    #[arg(long, value_name = "PID", value_parser = pid_argument, conflicts_with = "socket")]
    pub pid: Option<u32>,
    /// The socket of the shell's inspector.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub socket: Option<PathBuf>,
    /// The TARGET and the FUNCTION, then the arguments as typed. A text that starts with `-` comes after `--`.
    #[arg(value_name = "WORDS", allow_negative_numbers = true)]
    pub words: Vec<String>,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct LspArgs {
    /// Accepted and ignored: editors pass it.
    #[arg(long)]
    pub stdio: bool,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct McpArgs {
    /// Attaches to the shell of this process id.
    #[arg(long, value_name = "PID", value_parser = pid_argument, conflicts_with = "socket")]
    pub attach: Option<u32>,
    /// Attaches to the shell of this inspector socket.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub socket: Option<PathBuf>,
    /// Starts the program at PATH headless, as its own shell.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub headless: Option<String>,
    /// The execution backend of the headless shell.
    #[arg(long, value_enum)]
    pub backend: Option<McpBackend>,
    /// Answers the service SERVICE with the fake of FILE, or `fs` with DIR (repeatable; headless only).
    #[arg(long = "fake", value_name = "SERVICE=FILE")]
    pub fake: Vec<String>,
    /// Writes the calls of the fakes to FILE (headless only).
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub fake_log: Option<String>,
    /// Does not reload the program when its files change (headless only).
    #[arg(long)]
    pub no_reload: bool,
}

/// The backends of the headless MCP shell: the interpreter (the oracle) or the JIT.
#[derive(Clone, Copy, ValueEnum)]
pub enum McpBackend {
    Interp,
    Jit,
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
pub struct CompletionsArgs {
    /// The shell: bash, zsh or fish.
    #[arg(value_name = "SHELL")]
    pub shell: ShellName,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ShellName {
    Bash,
    Zsh,
    Fish,
}

impl ShellName {
    pub fn shell(self) -> clap_complete::Shell {
        match self {
            ShellName::Bash => clap_complete::Shell::Bash,
            ShellName::Zsh => clap_complete::Shell::Zsh,
            ShellName::Fish => clap_complete::Shell::Fish,
        }
    }
}

/// Parses the command line. Help and version are printed here (exit code 0); any other refusal is reported as E0024.
pub fn parse() -> Result<Command, ExitCode> {
    match Cli::try_parse_from(std::env::args_os()) {
        Ok(cli) => Ok(cli.command),
        Err(error) => match error.kind() {
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                print!("{}", error.render());
                Err(ExitCode::SUCCESS)
            }
            // A bare `kachel` or `kachel query` is a refusal, not a help text (clap would print the help for it).
            ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
                if std::env::args_os().nth(1).is_some_and(|name| name == "query") {
                    let message = "a subcommand is missing: `kachel query --help` lists them";
                    return Err(usage("query", ErrorKind::MissingSubcommand, message));
                }
                let message = "a subcommand is missing: `kachel --help` lists them";
                Err(report(&Cli::command().error(ErrorKind::MissingSubcommand, message)))
            }
            _ => Err(report(&error)),
        },
    }
}

/// The text of `kachel completions SHELL`: the script of clap_complete, for the program `kachel`.
pub fn completions(shell: ShellName) -> ExitCode {
    let mut command = Cli::command();
    clap_complete::generate(shell.shell(), &mut command, "kachel", &mut std::io::stdout());
    ExitCode::SUCCESS
}

/// A usage error of the command `command` (its usage and the arguments it names) with the message `message`.
pub fn usage(command: &str, kind: ErrorKind, message: impl std::fmt::Display) -> ExitCode {
    let mut root = Cli::command();
    let error = match root.find_subcommand_mut(command) {
        Some(sub) => {
            sub.set_bin_name(format!("kachel {command}"));
            sub.error(kind, message)
        }
        None => root.error(kind, message),
    };
    report(&error)
}

/// Prints a clap error as E0024: the text of clap without its leading `error: `, then exit code 2.
fn report(error: &clap::Error) -> ExitCode {
    let shown = error.render().to_string();
    let text = shown.strip_prefix("error: ").unwrap_or(&shown);
    eprint!("error[E0024]: {text}");
    ExitCode::from(2)
}

fn state_argument(text: &str) -> Result<String, String> {
    match crate::parse_state(text) {
        Some(_) => Ok(text.to_string()),
        None => {
            Err("expected PATH.NAME=JSON, such as `main.count=3`: the state of an instance and its JSON value".into())
        }
    }
}

fn size_argument(text: &str) -> Result<(u32, u32), String> {
    crate::parse_size(text).ok_or_else(|| "expected WxH, such as `320x40`".to_string())
}

fn scale_argument(text: &str) -> Result<f32, String> {
    match text.parse::<f32>() {
        Ok(n) if n.is_finite() && n > 0.0 => Ok(n),
        _ => Err("expected a positive number, such as `2`".into()),
    }
}

fn color_argument(text: &str) -> Result<[u8; 4], String> {
    kachel_syntax::color_rgba(text)
        .ok_or_else(|| "expected a colour as #RRGGBB or #RRGGBBAA, such as `#1e1e2e`".to_string())
}

fn milliseconds_argument(text: &str) -> Result<i64, String> {
    match text.parse::<i64>() {
        Ok(ms) if ms >= 0 => Ok(ms),
        _ => Err("expected a number of milliseconds, 0 or more, such as `500`".into()),
    }
}

fn runs_argument(text: &str) -> Result<usize, String> {
    match text.parse::<usize>() {
        Ok(n) if n >= 1 => Ok(n),
        _ => Err("expected a number of runs, 1 or more, such as `5`".into()),
    }
}

fn pid_argument(text: &str) -> Result<u32, String> {
    text.parse::<u32>().map_err(|_| "expected a process id, a number such as `1234`".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn undescribed(command: &clap::Command, path: &str, found: &mut Vec<String>) {
        let path = format!("{path} {}", command.get_name());
        if command.get_about().is_none() {
            found.push(path.clone());
        }
        found.extend(
            command
                .get_arguments()
                .filter(|arg| arg.get_help().is_none())
                .map(|arg| format!("{path}: {}", arg.get_id())),
        );
        for sub in command.get_subcommands() {
            undescribed(sub, &path, found);
        }
    }

    #[test]
    fn every_command_and_argument_has_a_description() {
        let mut found = Vec::new();
        undescribed(&Cli::command(), "", &mut found);
        assert!(found.is_empty(), "without a description: {found:?}");
    }

    #[test]
    fn the_definition_of_the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }
}
