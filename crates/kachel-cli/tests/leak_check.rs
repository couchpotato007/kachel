//! `KACHEL_LEAK_CHECK=1` (ADR 0054, point 6): a run that ends with a heap object alive exits with the internal error 70.
//! These programs run on both backends with the check on; each must finish with no object left.
mod common;

use std::fs;
use std::process::Command;

const PROGRAM: &str = "pub fn main()\n  var xs = []\n  var i = 0\n  while i < 3 do\n    xs = append(xs, \"item\" .. \"s\")\n    i = i + 1\n  end\n  print(len(xs))\n  print(xs[2])\nend\n";

#[test]
fn a_program_with_strings_and_arrays_leaves_no_object_alive_on_either_backend() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("leak_check");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    fs::write(dir.join("main.kl"), PROGRAM).expect("the program can be written");

    for backend in ["--backend=interp", "--backend=jit"] {
        let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
            .env("VK_ICD_FILENAMES", common::lavapipe_icd())
            .args(["run", backend, "main.kl"])
            .env("KACHEL_LEAK_CHECK", "1")
            .env_remove("NIRI_SOCKET")
            .env_remove("WAYLAND_DISPLAY")
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "{backend}: kachel failed: {stderr} {}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "3\nitems\n", "{backend}");
    }
}

/// The same check for `std/fuzzy` (#284): the native builds its positions as arrays of arrays, so each run must free them.
#[test]
fn a_fuzzy_search_leaves_no_object_alive_on_either_backend() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("leak_check_fuzzy");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    let program = "import \"std/fuzzy\"\n\npub fn main()\n  let names = [\"File Manager\", \"Confirm\", \"fire\"]\n  let hits = fuzzy.search(names, \"fm\", fn(n) [n] end)\n  print(len(hits))\n  print(hits[0].item)\nend\n";
    fs::write(dir.join("main.kl"), program).expect("the program can be written");

    for backend in ["--backend=interp", "--backend=jit"] {
        let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
            .env("VK_ICD_FILENAMES", common::lavapipe_icd())
            .args(["run", backend, "main.kl"])
            .env("KACHEL_LEAK_CHECK", "1")
            .env_remove("NIRI_SOCKET")
            .env_remove("WAYLAND_DISPLAY")
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "{backend}: kachel failed: {stderr} {}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "2\nFile Manager\n", "{backend}");
    }
}

/// The same check for `kachel/apps` (#285): the list of the programs is built from tuples, arrays and records, so each run
/// must free them. The run is headless, so the first list is read before `main` goes on.
#[test]
fn a_list_of_the_programs_leaves_no_object_alive_on_either_backend() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("leak_check_apps");
    let apps = dir.join("apps");
    fs::create_dir_all(&apps).expect("the test directory can be created");
    fs::write(
        apps.join("demo.desktop"),
        "[Desktop Entry]\nType=Application\nName=Demo\nKeywords=a;b;\nExec=demo %U\nActions=x;\n[Desktop Action x]\nName=X\nExec=demo --x\n",
    )
    .expect("the desktop file can be written");
    let program = "import \"kachel/apps\"\n\npub fn main()\n  let shown = apps.list()\n  print(len(shown))\n  print(shown[0].name)\n  print(len(shown[0].actions))\nend\n";
    fs::write(dir.join("main.kl"), program).expect("the program can be written");

    for backend in ["--backend=interp", "--backend=jit"] {
        let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
            .env("VK_ICD_FILENAMES", common::lavapipe_icd())
            .args(["run", "--headless", backend, "main.kl"])
            .env("KACHEL_LEAK_CHECK", "1")
            .env("KACHEL_APP_DIRS", &apps)
            .env_remove("NIRI_SOCKET")
            .env_remove("WAYLAND_DISPLAY")
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "{backend}: kachel failed: {stderr} {}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "1\nDemo\n1\n", "{backend}");
    }
}
