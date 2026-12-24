//! `kachel fmt` as a process, where it writes: the golden cases (`fmt/`) cover the output with `--check`.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn kachel(args: &[&str], dir: &PathBuf) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kachel")).args(args).current_dir(dir).output().expect("kachel runs")
}

#[test]
fn a_directory_is_formatted_in_place_and_a_broken_file_is_left() {
    let dir = std::env::temp_dir().join(format!("kachel-fmt-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ui/.hidden")).expect("the directories");
    let files = [
        ("main.kl", "let  a=1\n", "let a = 1\n"),
        ("ok.kl", "let b = 1\n", "let b = 1\n"),
        ("broken.kl", "let  c = \n", "let  c = \n"),
        ("ui/row.kl", "fn f()\n1\nend\n", "fn f()\n  1\nend\n"),
        ("ui/notes.txt", "let  a=1\n", "let  a=1\n"),
        ("ui/.hidden/x.kl", "let  a=1\n", "let  a=1\n"),
    ];
    for (file, text, _) in files {
        fs::write(dir.join(file), text).expect("a file");
    }
    let out = kachel(&["fmt", "."], &dir);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(1), "one file has a syntax error: {text}");
    assert!(text.starts_with("formatted ./main.kl\nformatted ./ui/row.kl\n./broken.kl:2:1: error[E0101]"), "{text}");
    for (file, _, wanted) in files {
        assert_eq!(fs::read_to_string(dir.join(file)).expect("a file"), wanted, "{file}");
    }
    let again = kachel(&["fmt", "ui"], &dir);
    assert_eq!((again.status.code(), again.stdout.len()), (Some(0), 0), "a second time there is nothing to do");
    let _ = fs::remove_dir_all(&dir);
}
