# 0117: The session lock is a program of its own, and only PAM opens it

Date: 2026-12-29 · Status: accepted (decided by the user in the M15 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
A lock screen needs the Wayland protocol `ext-session-lock-v1` and PAM; neither can be reached from Kachel. When the program that locked
dies, the compositor keeps the session locked, and a new program has to take over. The look should be Kachel code like
everything else, but code can be broken, and a lock that does not start leaves the machine open.

## Decision
1. **`kachel lock DIR` locks the session** and shows the Kachel program in `DIR`. It is a process of its own, apart from the shell, so a crash or a
   hot reload of the shell does not touch it.
2. **It always locks.** Kachel brings a plain fallback, one color and one password field. It appears when the program cannot be loaded
   or fails.
3. **Only a successful PAM check unlocks.** The language has no other way, so a mistake in the program cannot open the session.
4. **The session is locked first, with an empty surface**, and the program is loaded after that. The goal is under 500 ms from the start
   of the command until the session is locked.
5. **No hot reload and no inspector** while a real session is locked, so nothing can read the password.
6. **Password only.** The PAM service is `kachel`; without it `login` is used.
7. **The look is program code** in the example.

## Details (proposed by Claude, for review)
- The package is `kachel/lock`: one function gives the content for each output, and one checks a password with a callback. The callback gets the
  refusal as text. Checks run on a thread of their own, one at a time.
- After a success the program may show its leaving motion, for at most 1 s; then the session is unlocked.
- **When the fallback takes over:** a check error, a panic while the content is built, no first frame within 2 s, a handler that is busy for 5 s,
  or a fixed key chord. The chord is for a program that runs but has no way to enter a password.
- **A crash of the process:** a small parent process starts the lock again with the fallback. The compositor keeps the session locked meanwhile.
- A monitor that is plugged in while locked gets a surface too.
- **The shell starts it with `niri.spawn`** (ADR 0082). A process of `std/proc` is killed with the shell and would leave a locked session without
  a way in.
- The lock sets logind's `LockedHint` when the compositor confirms the lock, and takes it back when it unlocks. The shell reads this property to
  know that the session is locked.
- A second `kachel lock` while one is active ends with an error of its own.
- `TextField` gets a property for secret text: dots instead of letters, no copy, and no text in any answer of the inspector (ADR 0119). The Wi-Fi password
  uses it too.
- `libpam` is loaded at the first use, so a shell without a lock does not pay for it.
- **Headless,** `--fake lock=FILE` names the password that is accepted. `kachel lock` on a display refuses every fake.
- On NixOS the service is `security.pam.services.kachel = {};`. The guide says so.

## Alternatives
- **Part of the running shell:** shares its state and theme, but every fault of the shell becomes a fault of the lock.
- **An `unlock()` for the program:** simpler, and one wrong branch opens the session.
- **swaylock:** no look of its own; it stays possible for anyone who prefers it.

## Found on the machine (#307, slice 1)
- The `pam_unix.so` of the libpam of Nix refers to the helper `/run/wrappers/bin/unix_chkpwd` (checked with `grep -a` on the
  library, as `strings` is not in the container). Inside the devshell that path does not exist, so only the test services work here.
- `pam_exec.so` turns a failing script into `PAM_SYSTEM_ERR`, not `PAM_AUTH_ERR`. The test service therefore goes on to `pam_deny`
  (`[success=1 default=ignore]`) to get the refusal that `pam_unix` gives.
- With Debian's libpam a check runs as an ordinary user, through the setuid helper `unix_chkpwd`. A wrong password took 1.7 and
  3.4 s (the delay after a failure), so a check has a thread of its own.
- `pam_start` with a service that has no file does not fail: PAM takes the service `other`. So `kachel`, else `login` is decided by
  looking for the file.
- **Decided here (proposed, by Claude, for review):**
  - `kachel_lock::ready()` runs before the session is locked, and `kachel lock` does not lock when it fails: the libpam of Nix outside
    NixOS finds no helper and refuses the right password too, and without a service file `other` refuses everything. A lock that
    nobody can open is worse than an error that names the reason.
  - Only `pam_authenticate` runs, no `pam_acct_mgmt`: an expired account must not shut its user out of a running session.
  - libpam is never closed again, as a module may leave a thread or an exit handler behind.
- The library of the devshell is `linux-pam` 1.7.3 (`libpam.so.0`, `pam_start_confdir` available in the test build only).
