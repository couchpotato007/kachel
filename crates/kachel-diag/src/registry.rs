//! The registry of diagnostic codes. Every code has a title and an explain text (`kachel explain CODE`).

/// What the registry knows about one diagnostic code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeInfo {
    pub code: &'static str,
    pub title: &'static str,
    pub explain: &'static str,
}

/// All codes defined so far. Codes are stable once released; a ticket adds the codes it introduces.
pub const CODES: &[CodeInfo] = &[CodeInfo {
    code: "E0001",
    title: "file not found",
    explain: "\
E0001: file not found

kachel reads each path given on the command line. A path that does not exist gives this error,
for example because the file name is misspelled or the command runs in the wrong directory.

Wrong: the file is called empty.kl, not empty.kel.

    kachel check empty.kel

Corrected:

    kachel check empty.kl
",
}];

/// The registry entry for `code`, if the code is defined.
pub fn lookup(code: &str) -> Option<&'static CodeInfo> {
    CODES.iter().find(|info| info.code == code)
}

/// Codes that lack coverage: an empty explain text, or no golden test in `golden_texts` that
/// contains the code as `"code": "<CODE>"` (JSON) or `[<CODE>]` (text). `golden_texts` are the
/// contents of the expected `stdout` and `stderr` files. Returns the code strings, in table order.
pub fn missing_coverage(codes: &[CodeInfo], golden_texts: &[String]) -> Vec<String> {
    codes
        .iter()
        .filter(|info| {
            let json = format!("\"code\": \"{}\"", info.code);
            let text = format!("[{}]", info.code);
            let covered = golden_texts
                .iter()
                .any(|t| t.contains(&json) || t.contains(&text));
            info.explain.trim().is_empty() || !covered
        })
        .map(|info| info.code.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e0001_is_file_not_found_with_wrong_and_corrected_examples() {
        let info = lookup("E0001").expect("E0001 is registered");
        assert_eq!(info.title, "file not found");
        assert!(info.explain.contains("Wrong:"), "explain needs a wrong example");
        assert!(info.explain.contains("Corrected:"), "explain needs a corrected example");
    }

    #[test]
    fn unknown_code_is_not_found() {
        assert!(lookup("E9999").is_none());
    }

    #[test]
    fn coverage_counts_json_and_text_golden_mentions() {
        let codes = [
            CodeInfo { code: "E1", title: "t", explain: "e" },
            CodeInfo { code: "E2", title: "t", explain: "e" },
        ];
        let golden = vec![
            r#"{"diagnostics": [{"code": "E1"}]}"#.to_string(),
            "x.kl:1:1: error[E2]: m\n".to_string(),
        ];
        assert!(missing_coverage(&codes, &golden).is_empty());
        assert_eq!(missing_coverage(&codes, &[]), vec!["E1", "E2"]);
    }
}
