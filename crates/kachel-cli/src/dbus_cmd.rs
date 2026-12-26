//! `kachel dbus` (ADR 0102, point 2, #264): makes a Kachel package from the description of a D-Bus interface. The
//! description is an XML file, or the answer of a service on the bus (`--service`, the only part that connects to a bus).
//! The package goes to stdout, or to a file with `--out`. The generator is in `dbus_gen`; `--serve` makes the serving side.

use crate::cli::DbusArgs;
use crate::{file_not_found, print_report, query_error};
use kachel_diag::{Diagnostic, Pos, Report, Severity, Span};
use std::path::Path;
use std::process::ExitCode;

/// Where the description came from: the file's path, or the service and its object, which name the diagnostics.
struct Source {
    name: String,
    xml: String,
}

pub fn dbus_command(args: DbusArgs) -> ExitCode {
    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    let text = match source(&args) {
        Ok(source) => generate_from(&args, source, &mut report),
        Err(diagnostic) => {
            report.diagnostics.push(diagnostic);
            None
        }
    };
    if report.diagnostics.is_empty() {
        if let Some(text) = text {
            if let Some(out) = &args.out {
                return write_out(out, &text, args.json);
            }
            print!("{text}");
            return ExitCode::SUCCESS;
        }
    }
    print_report(&report, args.json);
    ExitCode::from(1)
}

/// The XML of the description: the file, or the answer of the service.
fn source(args: &DbusArgs) -> Result<Source, Diagnostic> {
    match (&args.file, &args.service) {
        (Some(file), _) => match std::fs::read_to_string(file) {
            Ok(xml) => Ok(Source { name: file.clone(), xml }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(file_not_found(file)),
            Err(e) => Err(file_error("E0001", format!("cannot read {file}: {e}"), file)),
        },
        (None, Some(service)) => {
            let path = args.path.clone().unwrap_or_default();
            let name = format!("service {service} at {path}");
            match kachel_ir::introspect(args.system, service, &path) {
                Ok(xml) => Ok(Source { name, xml }),
                Err(reply) => {
                    Err(file_error("E0045", format!("no description: {}: {}", reply.name, reply.message), &name))
                }
            }
        }
        (None, None) => Err(file_error(
            "E0010",
            "give a description: FILE.xml, or --service NAME --path PATH".to_string(),
            "kachel dbus",
        )),
    }
}

/// The package of the description, or `None` after its problems are in `report`.
fn generate_from(args: &DbusArgs, source: Source, report: &mut Report) -> Option<String> {
    report.files_checked = 1;
    let description = match crate::dbus_gen::parse(&source.xml) {
        Ok(description) => description,
        Err(failure) => {
            report.diagnostics.push(Diagnostic {
                code: "E0044".into(),
                severity: Severity::Error,
                message: failure.message,
                file: source.name,
                span: point(failure.line, failure.column),
                labels: vec![],
                notes: vec![],
                fixes: vec![],
            });
            return None;
        }
    };
    let interface = match crate::dbus_gen::select(&description, args.interface.as_deref()) {
        Ok(interface) => interface,
        Err(message) => {
            report.diagnostics.push(query_error("E0010", message, &source.name));
            return None;
        }
    };
    Some(if args.serve { crate::dbus_gen::generate_serving(interface) } else { crate::dbus_gen::generate(interface) })
}

/// Writes the package to `out`, over an old one. Its directory must exist; nothing is printed.
fn write_out(out: &str, text: &str, json: bool) -> ExitCode {
    let mut report = Report { diagnostics: Vec::new(), files_checked: 1 };
    let directory = Path::new(out).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if !directory.is_dir() {
        report.diagnostics.push(file_error("E0001", format!("the directory of {out} does not exist"), out));
    } else if let Err(e) = std::fs::write(out, text) {
        report.diagnostics.push(file_error("E0001", format!("cannot write {out}: {e}"), out));
    }
    if report.diagnostics.is_empty() {
        return ExitCode::SUCCESS;
    }
    print_report(&report, json);
    ExitCode::from(1)
}

/// A diagnostic about a whole file or source: no place in its text.
fn file_error(code: &str, message: String, file: &str) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        severity: Severity::Error,
        message,
        file: file.into(),
        span: point(0, 0),
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    }
}

/// A span at one place of the XML (line and column from 1; 0 for none).
fn point(line: u32, column: u32) -> Span {
    let at = Pos { line: line as usize, col: column as usize };
    Span { start: at, end: at }
}
