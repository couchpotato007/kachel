//! The natives of `kachel/polkit` (ADR 0121, #351): the conversation with the helper of polkit (`talk`), the user of the run,
//! and the names that polkit's details need. The conversation is native because the password goes to the helper, and it is
//! a live source of the loop: its lines reach the program as they come.

pub mod talk;

/// The variable that names the helper: a stand-in in a test, taken before the usual paths.
pub const HELPER_VARIABLE: &str = "KACHEL_POLKIT_HELPER";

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

/// The session of the run from the environment (`XDG_SESSION_ID`), or the empty text. The package asks logind when it is empty.
pub fn session() -> String {
    std::env::var("XDG_SESSION_ID").unwrap_or_default()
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
