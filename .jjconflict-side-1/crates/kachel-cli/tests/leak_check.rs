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

/// The same check for `kachel/audio` (#287, ADR 0113): the listing is built from tuples, arrays and records, and a scripted
/// event changes it while the program runs, so each run must free what the first reading and the event leave behind. The
/// program also sets a volume and a mute (#288), whose listing and result values must be freed too.
/// The run is headless with the fakes, and its fake clock ends the run at 300 ms.
#[test]
fn a_listing_of_the_audio_that_changes_leaves_no_object_alive_on_either_backend() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("leak_check_audio");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    fs::write(
        dir.join("audio.json"),
        r#"{"devices": [{"id": 40, "name": "speakers", "title": "Speakers", "default": true}, {"id": 41, "name": "hdmi"}],
            "streams": [],
            "events": [{"after_ms": 100, "devices": [{"id": 40, "name": "speakers", "title": "Speakers", "default": true}]}]}"#,
    )
    .expect("the fake audio file can be written");
    fs::write(dir.join("clock.json"), r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:00.300Z"}"#)
        .expect("the fake clock can be written");
    let program = "import \"kachel/audio\"\nimport \"std/time\"\nimport \"std/array\"\n\nfn names(xs: [audio.Device]): string\n  array.fold(xs, \"\", fn(acc, d) if acc == \"\" then d.title else \"{acc},{d.title}\" end end)\nend\n\nfn result(r: Result[(), string]): string\n  match r\n    Ok(_) => \"ok\"\n    Err(reason) => reason\n  end\nend\n\npub fn main()\n  print(names(audio.outputs()))\n  time.after(150ms, fn()\n    print(names(audio.outputs()))\n    print(len(audio.streams()))\n    print(result(audio.set_volume(40, 0.5)))\n    print(result(audio.set_muted(40, true)))\n  end)\nend\n";
    fs::write(dir.join("main.kl"), program).expect("the program can be written");

    for backend in ["--backend=interp", "--backend=jit"] {
        let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
            .env("VK_ICD_FILENAMES", common::lavapipe_icd())
            .args(["run", "--headless", "--fake", "time=clock.json", "--fake", "audio=audio.json", backend, "main.kl"])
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
        assert_eq!(String::from_utf8_lossy(&output.stdout), "Speakers,hdmi\nSpeakers\n0\nok\nok\n", "{backend}");
    }
}

/// The same check for `kachel/brightness` (ADR 0114): the listing, the display and the answers of a set are built as values and
/// must be freed on both backends, with the fake and with no backlight.
#[test]
fn a_brightness_listing_and_its_sets_leave_no_object_alive_on_either_backend() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("leak_check_brightness");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    let program = "import \"kachel/brightness\"\n\nfn show(r: Result[(), brightness.Problem])\n  match r\n    Ok(_) => print(\"ok\")\n    Err(reason) => print(reason.text)\n  end\nend\n\npub fn main()\n  print(\"displays {len(brightness.displays())}\")\n  match brightness.display()\n    Some(d) => print(\"first {d.name} {d.value}\")\n    None => print(\"none\")\n  end\n  brightness.set(\"intel_backlight\", 0.25, show)\n  brightness.set(\"nothing\", 0.25, show)\nend\n";
    fs::write(dir.join("main.kl"), program).expect("the program can be written");
    fs::write(
        dir.join("brightness.json"),
        r#"{"displays": [{"name": "intel_backlight", "brightness": 400, "max": 1000}]}"#,
    )
    .expect("the fake brightness file can be written");

    for backend in ["--backend=interp", "--backend=jit"] {
        let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
            .env("VK_ICD_FILENAMES", common::lavapipe_icd())
            .args(["run", backend, "--headless", "--fake", "brightness=brightness.json", "main.kl"])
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
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "displays 1\nfirst intel_backlight 0.4\nok\nthere is no display with the name \"nothing\"\n",
            "{backend}"
        );
    }
}

/// The same check for `kachel/dbus` `text_of` and `bytes_of` (#301): each makes a `Bytes` or a string that must be freed.
#[test]
fn a_text_and_its_bytes_leave_no_object_alive_on_either_backend() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("leak_check_text");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    let program = "import \"kachel/dbus\"\n\npub fn main()\n  let b = dbus.bytes_of(\"héllo\")\n  match dbus.text_of(b)\n    Some(s) => print(s)\n    None => print(\"none\")\n  end\n  print(dbus.bytes_len(dbus.bytes_of(\"\")))\nend\n";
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
        assert!(output.status.success(), "{backend}: kachel failed: {stderr}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "héllo\n0\n", "{backend}");
    }
}
