//! The perf JIT map of compiled Kachel code (`KACHEL_PERF_MAP=1`, ADR 0057, 83-A). After a compilation, one line per
//! compiled function is appended to `/tmp/perf-<pid>.map`, the format `perf report` reads for JIT code:
//! `<start hex> <size hex> <name>`. The names are `kachel:<instance name>`, so a profile shows Kachel functions by
//! their source names.

use std::io::Write;

/// Whether the perf map is written: the environment variable `KACHEL_PERF_MAP` is `1`.
pub(crate) fn enabled() -> bool {
    std::env::var_os("KACHEL_PERF_MAP").is_some_and(|value| value == "1")
}

/// One line of the perf map for the function at `start` of `size` bytes, named `kachel:<name>`.
pub(crate) fn line(start: usize, size: usize, name: &str) -> String {
    format!("{start:x} {size:x} kachel:{name}\n")
}

/// Appends the lines of `functions` (start, size, instance name) to `/tmp/perf-<pid>.map`.
pub(crate) fn append(functions: &[(usize, usize, String)]) -> std::io::Result<()> {
    let path = format!("/tmp/perf-{}.map", std::process::id());
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    for (start, size, name) in functions {
        file.write_all(line(*start, *size, name).as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::line;

    #[test]
    fn a_line_is_hex_start_hex_size_and_the_kachel_name() {
        assert_eq!(line(0x7f00_1000, 0x2a, "fib"), "7f001000 2a kachel:fib\n");
    }

    #[test]
    fn the_name_is_kept_verbatim_with_spaces_and_symbols() {
        // perf reads the name as the rest of the line, so an instance name with spaces stays one name.
        assert_eq!(line(0x10, 0x1, "Vec<i64>.push"), "10 1 kachel:Vec<i64>.push\n");
    }
}
