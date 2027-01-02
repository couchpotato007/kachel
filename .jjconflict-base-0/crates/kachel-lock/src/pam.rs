//! The PAM calls of the check (ADR 0117). `libpam.so.0` is opened when a check starts, with `libloading`, and
//! never closed: a module may leave a thread or an exit handler behind.
//!
//! The conversation answers an echo-off prompt with the password, ignores the text and error messages, and fails the rest
//! (an echo-on prompt is not answered). The answers are allocated with `calloc`; PAM frees them. Only `pam_authenticate`
//! runs: `pam_acct_mgmt` is not called, so an expired account keeps the session it has. `pam_setcred` runs after a success
//! and its result is ignored.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::mem::ManuallyDrop;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::ptr::{copy_nonoverlapping, null_mut};

use crate::checker::Start;
use crate::secret::{wipe, Secret};
use crate::{Answer, Granted, Refused};

/// The library of PAM, opened at the first check.
const LIBRARY: &str = "libpam.so.0";

const PAM_SUCCESS: c_int = 0;
const PAM_AUTH_ERR: c_int = 7;
const PAM_CRED_INSUFFICIENT: c_int = 8;
const PAM_USER_UNKNOWN: c_int = 10;
const PAM_MAXTRIES: c_int = 11;
const PAM_BUF_ERR: c_int = 5;
const PAM_CONV_ERR: c_int = 19;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;
const PAM_MAX_NUM_MSG: c_int = 32;
const PAM_REINITIALIZE_CRED: c_int = 0x8;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type ConvFn = extern "C" fn(c_int, *mut *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int;

#[repr(C)]
struct PamConv {
    conv: Option<ConvFn>,
    appdata_ptr: *mut c_void,
}

type PamStart = unsafe extern "C" fn(*const c_char, *const c_char, *const PamConv, *mut *mut c_void) -> c_int;
#[cfg(test)]
type PamStartConfdir =
    unsafe extern "C" fn(*const c_char, *const c_char, *const PamConv, *const c_char, *mut *mut c_void) -> c_int;
type PamFlagged = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type PamStrerror = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;

/// The functions of libpam. The library is never closed, so the pointers stay good.
pub(crate) struct Library {
    start: PamStart,
    #[cfg(test)]
    start_confdir: PamStartConfdir,
    authenticate: PamFlagged,
    setcred: PamFlagged,
    end: PamFlagged,
    strerror: PamStrerror,
}

/// The service: `kachel` if its file is in `/etc/pam.d` or `/usr/lib/pam.d`, else `login`. PAM would fall back to `other` for a
/// service with no file, so the file is looked for here.
pub(crate) fn service_for(has_file: impl Fn(&Path) -> bool) -> &'static str {
    if has_file(Path::new("/etc/pam.d/kachel")) || has_file(Path::new("/usr/lib/pam.d/kachel")) {
        "kachel"
    } else {
        "login"
    }
}

/// The text of a failed check, by the PAM code. The strerror text is only called for the other codes.
pub(crate) fn refusal_text(code: c_int, strerror: impl FnOnce() -> String) -> String {
    match code {
        PAM_AUTH_ERR | PAM_USER_UNKNOWN | PAM_CRED_INSUFFICIENT => "wrong password".to_string(),
        PAM_MAXTRIES => "too many attempts".to_string(),
        _ => format!("the password cannot be checked: {}", strerror()),
    }
}

/// Opens the library `name` and its functions; the refusal names the library.
pub(crate) fn load(name: &str) -> Result<Library, Refused> {
    let failed = || Refused::new(format!("the password cannot be checked: {name} cannot be loaded"));
    // SAFETY: opening libpam runs its initialisers; it is the system's library of the login stack.
    let library = ManuallyDrop::new(unsafe { libloading::Library::new(name) }.map_err(|_| failed())?);
    // SAFETY: each symbol has the signature of the PAM manual (`security/pam_appl.h`); the copies are plain function pointers
    // into a library that is never closed.
    unsafe {
        Ok(Library {
            start: *library.get::<PamStart>(b"pam_start\0").map_err(|_| failed())?,
            #[cfg(test)]
            start_confdir: *library.get::<PamStartConfdir>(b"pam_start_confdir\0").map_err(|_| failed())?,
            authenticate: *library.get::<PamFlagged>(b"pam_authenticate\0").map_err(|_| failed())?,
            setcred: *library.get::<PamFlagged>(b"pam_setcred\0").map_err(|_| failed())?,
            end: *library.get::<PamFlagged>(b"pam_end\0").map_err(|_| failed())?,
            strerror: *library.get::<PamStrerror>(b"pam_strerror\0").map_err(|_| failed())?,
        })
    }
}

/// Whether a password can be checked on this machine at all. A lock asks this before it locks: a check that refuses the right
/// password too would shut the user out of the session.
pub fn ready() -> Result<(), Refused> {
    let library = load(LIBRARY)?;
    current_user().map_err(Refused::new)?;
    // SAFETY: a `Dl_info` of zeros is valid, and dladdr only looks the address up.
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    let found = unsafe { libc::dladdr(library.start as *const c_void, &mut info) };
    let path = if found == 0 || info.dli_fname.is_null() {
        PathBuf::new()
    } else {
        // SAFETY: a found address has the path of its library, which stays loaded.
        PathBuf::from(unsafe { CStr::from_ptr(info.dli_fname) }.to_string_lossy().into_owned())
    };
    readiness(&path, |path| path.exists())
}

/// The rules of `ready`. The libpam of Nix has the path of its helper built in, and only NixOS has the helper there; a service
/// with no file falls back to `other`, which refuses everything on most systems.
pub(crate) fn readiness(library: &Path, exists: impl Fn(&Path) -> bool) -> Result<(), Refused> {
    if library.starts_with("/nix/store") && !exists(Path::new("/run/wrappers/bin/unix_chkpwd")) {
        return Err(Refused::new(
            "the password cannot be checked: the libpam of Nix needs /run/wrappers/bin/unix_chkpwd, which only NixOS has",
        ));
    }
    let service = service_for(&exists);
    if service == "login" && !exists(Path::new("/etc/pam.d/login")) && !exists(Path::new("/usr/lib/pam.d/login")) {
        return Err(Refused::new("the password cannot be checked: PAM has neither the service kachel nor login"));
    }
    Ok(())
}

/// The user of the process (`getuid`, then `getpwuid_r`), never `$USER`.
fn current_user() -> Result<CString, String> {
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as c_char; 16 * 1024];
    let mut found: *mut libc::passwd = null_mut();
    // SAFETY: the entry and the buffer are valid for the size given; `found` is set only to a pointer into them.
    let code = unsafe { libc::getpwuid_r(libc::getuid(), &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut found) };
    if code != 0 || found.is_null() {
        return Err("the password cannot be checked: the user of this process is unknown".to_string());
    }
    // SAFETY: a found entry has a name that lives in the buffer, which is still alive here.
    Ok(unsafe { CStr::from_ptr(entry.pw_name) }.to_owned())
}

/// Runs one check with the service `service`, the password `password` and the user of the process.
pub(crate) fn authenticate(start: &Start, service: &str, password: &Secret) -> Answer {
    // A password with a NUL byte cannot be handed to PAM as text: it is a wrong one, and no call is made.
    if password.bytes().contains(&0) {
        return Err(Refused::new("wrong password"));
    }
    let library = load(LIBRARY)?;
    let user = current_user().map_err(Refused::new)?;
    let service =
        CString::new(service).map_err(|_| Refused::new("the password cannot be checked: bad service name"))?;
    let conversation = Conversation { password: password.bytes() };
    let conv = PamConv { conv: Some(converse), appdata_ptr: &conversation as *const Conversation as *mut c_void };

    let mut handle: *mut c_void = null_mut();
    // SAFETY: the strings and the conversation live for the calls; `handle` receives the handle that `pam_end` frees.
    let code = unsafe {
        match start {
            Start::Default => (library.start)(service.as_ptr(), user.as_ptr(), &conv, &mut handle),
            #[cfg(test)]
            Start::Confdir(dir) => {
                let dir = CString::new(dir.to_string_lossy().as_bytes()).map_err(|_| Refused::new("bad directory"))?;
                (library.start_confdir)(service.as_ptr(), user.as_ptr(), &conv, dir.as_ptr(), &mut handle)
            }
        }
    };
    if code != PAM_SUCCESS {
        return Err(Refused::new(refusal_text(code, || strerror(&library, null_mut(), code))));
    }

    // SAFETY: `handle` is the one that `pam_start` returned; it is ended below on every path.
    let code = unsafe { (library.authenticate)(handle, 0) };
    let answer = if code == PAM_SUCCESS {
        // SAFETY: as above; the result of the credentials is ignored, a session is not refused for it.
        unsafe { (library.setcred)(handle, PAM_REINITIALIZE_CRED) };
        Ok(Granted(()))
    } else {
        Err(Refused::new(refusal_text(code, || strerror(&library, handle, code))))
    };
    // SAFETY: the handle is ended once, with the last code.
    unsafe { (library.end)(handle, code) };
    answer
}

fn strerror(library: &Library, handle: *mut c_void, code: c_int) -> String {
    // SAFETY: pam_strerror takes a handle or null and returns a static text or null.
    let text = unsafe { (library.strerror)(handle, code) };
    if text.is_null() {
        return "unknown error".to_string();
    }
    // SAFETY: a non-null result is a NUL-terminated text that PAM keeps.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

/// What the conversation answers with: the password, which lives in the check's thread.
struct Conversation<'a> {
    password: &'a [u8],
}

extern "C" fn converse(
    count: c_int,
    messages: *mut *const PamMessage,
    responses: *mut *mut PamResponse,
    appdata: *mut c_void,
) -> c_int {
    // A panic must not cross the C frames of PAM.
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `appdata` is the `Conversation` of `authenticate`, alive for the whole call.
        let conversation = unsafe { &*(appdata as *const Conversation) };
        // SAFETY: PAM passes `count` messages and an array of response slots.
        unsafe { answer(count, messages, responses, conversation.password) }
    }))
    .unwrap_or(PAM_CONV_ERR)
}

/// Fills the responses of the messages: the password for an echo-off prompt, nothing for a message, and an error otherwise.
///
/// # Safety
/// `messages` must point to `count` message pointers and `responses` to a writable pointer slot.
unsafe fn answer(
    count: c_int,
    messages: *mut *const PamMessage,
    responses: *mut *mut PamResponse,
    password: &[u8],
) -> c_int {
    if count <= 0 || count > PAM_MAX_NUM_MSG || messages.is_null() || responses.is_null() {
        return PAM_CONV_ERR;
    }
    let out = libc::calloc(count as usize, std::mem::size_of::<PamResponse>()) as *mut PamResponse;
    if out.is_null() {
        return PAM_BUF_ERR;
    }
    for index in 0..count {
        let message = *messages.add(index as usize);
        let slot = out.add(index as usize);
        match (*message).msg_style {
            PAM_PROMPT_ECHO_OFF => {
                let copy = libc::calloc(password.len() + 1, 1) as *mut c_char;
                if copy.is_null() {
                    free_responses(out, index);
                    *responses = null_mut();
                    return PAM_BUF_ERR;
                }
                copy_nonoverlapping(password.as_ptr(), copy as *mut u8, password.len());
                (*slot).resp = copy;
            }
            PAM_ERROR_MSG | PAM_TEXT_INFO => {}
            // PAM_PROMPT_ECHO_ON and any other style: the lock does not answer it.
            _ => {
                free_responses(out, count);
                *responses = null_mut();
                return PAM_CONV_ERR;
            }
        }
    }
    *responses = out;
    PAM_SUCCESS
}

/// Frees the first `count` responses, wiping the copies of the password first.
///
/// # Safety
/// `out` must be an array of at least `count` responses made by `answer`.
unsafe fn free_responses(out: *mut PamResponse, count: c_int) {
    for index in 0..count {
        let slot = out.add(index as usize);
        if !(*slot).resp.is_null() {
            let length = CStr::from_ptr((*slot).resp).to_bytes().len();
            wipe(std::slice::from_raw_parts_mut((*slot).resp as *mut u8, length));
            libc::free((*slot).resp as *mut c_void);
        }
    }
    libc::free(out as *mut c_void);
}
