//! The repository stays `rustfmt`-clean (`rustfmt.toml` at the workspace root).

use std::path::Path;
use std::process::Command;

#[test]
fn workspace_is_rustfmt_clean() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new(env!("CARGO"))
        .args(["fmt", "--all", "--check"])
        .current_dir(&root)
        .output()
        .expect("cargo fmt can be run");
    assert!(
        output.status.success(),
        "cargo fmt --all --check failed; run `cargo fmt --all`:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
}
