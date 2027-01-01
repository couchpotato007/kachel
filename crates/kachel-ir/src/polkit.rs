//! The natives of `kachel/polkit` (ADR 0121, #351): the helper that checks a password, the user of the run, and the names
//! that polkit's details need. They are plain reads; the conversation with the helper is `std/proc` (a spawn with the
//! cookie and the password on its stdin), and polkit's bus calls are `kachel/dbus`.

use crate::icons;

/// The variable that names the helper: a stand-in in a test, taken before the usual paths.
pub const HELPER_VARIABLE: &str = "KACHEL_POLKIT_HELPER";

/// The helper of polkit that checks a password, where the system puts it (`polkit-agent-helper-1`, which is setuid root:
/// Kachel brings no setuid program of its own).
const HELPERS: [&str; 3] = [
    "/run/wrappers/bin/polkit-agent-helper-1",
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-agent-helper-1",
];

/// The helper of this run: the path named by `KACHEL_POLKIT_HELPER`, else the first helper of the system. A headless run
/// has none unless the variable names one, so it talks to nothing. Empty when there is none.
pub fn helper() -> String {
    if let Some(path) = std::env::var_os(HELPER_VARIABLE).filter(|p| !p.is_empty()) {
        return path.to_string_lossy().into_owned();
    }
    if icons::headless() {
        return String::new();
    }
    HELPERS.iter().find(|p| std::path::Path::new(p).is_file()).map(|p| p.to_string()).unwrap_or_default()
}

/// The user id of the run.
pub fn uid() -> i64 {
    // SAFETY: `getuid` has no arguments and cannot fail.
    i64::from(unsafe { libc::getuid() })
}

/// The name of the user with the id `uid`, or the empty text when there is none.
pub fn user_name(uid: i64) -> String {
    let Ok(uid) = libc::uid_t::try_from(uid) else {
        return String::new();
    };
    // SAFETY: `getpwuid` returns a pointer to static data or null; the name is copied before the next call.
    unsafe {
        let entry = libc::getpwuid(uid);
        if entry.is_null() {
            return String::new();
        }
        std::ffi::CStr::from_ptr((*entry).pw_name).to_string_lossy().into_owned()
    }
}

/// The session of the run, for polkit's subject: `XDG_SESSION_ID`, else the audit session of the process, else the empty text.
pub fn session() -> String {
    if let Some(id) = std::env::var_os("XDG_SESSION_ID").filter(|id| !id.is_empty()) {
        return id.to_string_lossy().into_owned();
    }
    std::fs::read_to_string("/proc/self/sessionid").map(|s| s.trim().to_string()).unwrap_or_default()
}

/// The locale of the messages of polkit: the first of `LC_ALL`, `LC_MESSAGES` and `LANG` that is set, else `C`.
pub fn locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "C".to_string())
}

/// The name of the process `pid` (its `comm`), or the empty text when it is gone.
pub fn comm(pid: &str) -> String {
    let Ok(pid) = pid.parse::<u32>() else {
        return String::new();
    };
    std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|s| s.trim_end().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_of_the_run_has_a_name() {
        assert!(!user_name(uid()).is_empty());
    }

    #[test]
    fn a_missing_process_has_no_name() {
        assert_eq!(comm("-1"), "");
    }
}
