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
- **When the fallback takes over:** a check error, a panic while the content is built, no first frame within 5 s (first planned: 2 s; see "Built (#309)"), a handler that is busy for 5 s,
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

## Built (#307)
`kachel lock` locks a display and shows the fallback (`crates/kachel-cli/src/fallback.kl`). The parts: `kachel-lock` (PAM and the fake),
the package `kachel/lock` (`crates/kachel-ir/src/lock.rs`), the protocol (`crates/kachel-wayland/src/lock.rs`), the command
(`crates/kachel-cli/src/lock_cmd.rs`) and `LockedHint` (`crates/kachel-ir/src/dbus/hint.rs`).

- **The proof:** `kachel_lock::Granted` is made only by a granted check, and `SurfaceBackend::unlock` takes it by value. That is the only
  place that unlocks.
- **Tests:** `crates/kachel-lock-test` is a crate of its own that is never packaged. Its binary is the display lock with a known password, so the
  released `kachel` has none in it. Its tests lock a nested niri, and a headless sway for the monitor that is added while locked.
- **Measured** in the nested niri (debug build): 22 to 160 ms from the start of the command until `locked`. `KACHEL_LOCK_LOG=1` prints the time.
- **Found by the tests:** niri gives the keyboard to the lock surface together with `locked`, before the program is open. The surface that was
  entered is kept, and the lock screen takes the focus when it opens; before that no key reached the field. And the client's state must be
  dropped before its connection: the Vulkan driver crashed after the unlock.
- **Not covered by a test:** a compositor without the protocol (both niri and sway have it; only the error is unit tested), PAM with a real password
  (for the user's acceptance, #314), and a system bus that takes `SetLockedHint` and never answers (the wait is limited to 1 s in the code).
- **Decided here (proposed, by Claude, for review):**
  - Order on a display: `ready()`, then the lock, then the program is read. A program that cannot be read leaves the session locked.
  - The lock on a display runs on the interpreter: it starts at once, and nothing in it needs compiled code.
  - On a display `--fake`, `--fake-log`, `--inspect-socket` and `--backend` are refused (E0010), and `--backend=both` everywhere.
  - A headless run that ends without a granted check exits with 1.
  - "a check is running" is an answer to the program and no refusal of the password.
  - A panic in the callback of a granted check does not keep the session locked: PAM has decided.
  - A frame that does not have the size of the last configure is not committed, as the protocol ends the client for it.
  - `LockedHint` stays true when the lock ends without an unlock, because the session is still locked. A failure of logind is silent.
  - Keys pressed before the field is there were dropped; #308 keeps them.

## Built (#308)
`kachel lock DIR` shows a program (`display_program` in `crates/kachel-cli/src/lock_cmd.rs`), checked by the same code as
`kachel run` (`analyse_program`).

- **Tests:** the program on a real lock is in `crates/kachel-lock-test` (`tests/programs/`): its colour, a refusal and the leaving colour are seen
  in the nested niri, a type error shows the fallback, and keys typed while the program is still busy unlock. The states are in the golden case
  `inspect/lock_program`.
- **Found by the tests:** a node takes keys only from the first frame on. Keys that were given to the program when its screen opened
  were lost, so they wait for the first frame that is presented.
- **Decided here (proposed, by Claude, for review):**
  - The program asks for its leaving motion with `lock.linger(time)`. Kachel does not look for running motion by itself: a clock or a
    shader that never settles would always cost the whole second. The time is limited to 1 s.
  - During the linger further checks are refused as busy, and the unlock cannot be taken back.
  - The keys before the first frame are kept, at most 256. They are dropped when the keyboard leaves the screen: half a password must not
    reach another field.
  - A program that cannot be read or has errors shows the fallback already now (point 2). The other cases of the fallback come with #309.
  - The errors of the program are printed as `kachel run` prints them, and the exit code is that of the lock: 0 after the unlock.

## Built (#309)
Whatever is wrong with the lock program, the built-in fallback takes over and the password opens the session. There are two ways:

- **In place**, in the same process: a panic of `main` or of a component, a program that ends without a screen, and the key chord. The shell
  takes the fallback as a reload takes a new program (`Shell::rescue`), so the lock and its surfaces stay. One gate, at the start of
  `Shell::commit`, keeps an error node (with a component name and code) from ever reaching the screen.
- **With a new process**: `kachel lock` is a parent that only starts a child and waits (`supervise` in `lock_cmd.rs`). The child locks and runs
  the program. A thread cannot stop a program that hangs, so a watchdog thread ends the child, and the parent starts one with the fallback.

- **Tests:** golden `inspect/lock_rescue_panic`, `inspect/lock_rescue_chord`, `inspect/lock_leaving_panic`, `run/lock_rescue_*`; in the nested niri
  (`crates/kachel-lock-test`) a killed child, a killed parent, a handler that hangs, a program that shows nothing, a content panic and the chord.
  Measured there: 1.3 s from the kill to the fallback, 5.9 s from the Return of a hanging handler to it. No picture in between shows the window.
- **Decided here (proposed, by Claude, for review):**
  - Both limits are 5 s, on a monotonic clock, and nothing changes them. 2 s for the first frame would end a good program on a slow cold start;
    the chord is there meanwhile. The fallback has no watchdog.
  - The chord is Ctrl+Alt+Escape. The render side takes it before the program sees any key.
  - The fallback gets no state of the program: a state of the same name (`typed`, `checking`) would be a wrong value in it.
  - A panic in a handler or a timer ends nothing.
  - A grant wins over everything: when the content panics during the leaving motion, the session is unlocked at once. A program that hangs
    then is ended by the watchdog, and the fallback asks again.
  - Found by the tests: a killed lock and its fallback can draw the same picture, so a test must wait for the second lock before it types.
  - Exit codes of the child: 0 unlocked, 1 nothing was locked, 3 locked and ended without an unlock, 4 no display. The parent passes on 0, and 1 of the
    first child. After a failure it tries again, at most once per second, until the display is gone. If another locker took over in the
    meantime, the session is locked once more after that one unlocks: safe, at the price of a second password.
  - The parent and the child do not end each other. When the parent is killed, the child keeps the lock and can still be unlocked.

## Built (#310)
The sample bar has a lock program (`examples/bar/lock`) and a package `session` that starts it.

- **Tests:** golden `inspect/bar_lock` (the screen), `inspect/bar_session` (call, signal, warning), `inspect/bar_control` (the button),
  `inspect/lock_start`, `run/lock_start_in_derived`; in the nested niri the bar locks by the call, is killed, and the password unlocks; then
  the same by the `Lock` signal. Measured there: 180 to 250 ms from the call to `LockedHint`.
- **Decided here (proposed, by Claude, for review):**
  - `lock.start(program)` is an action of the package, not a recipe with `niri.spawn`: the recipe needs the absolute path of the program and
    of the binary, and niri has neither the directory nor always the `PATH` of the shell. It starts the running executable; after an update
    in place the file of the same name, else the word `kachel`.
  - The bar locks at once and without a question, and never asks `LockedHint` first. 5 s later it warns when the hint is not true; without
    a session in logind it cannot know, and is silent.
  - `Unlock` of logind is ignored.
  - The session is that of `GetSession("auto")`: logind sends its signals from the real path, not from `/session/auto`.
  - The lock screen does not follow the clock format of the bar, and an empty Return does nothing in it.
- **What the example had to work around:**
  - Imports start at the project root, and the lock program is a project of its own, so `lock/` has symlinks to the packages `theme`,
    `wallpaper` and `catppuccin` of the bar. A copy of the bar must keep them.
  - A function of the bar cannot be called `lock` next to the package `lock`; it is `lock_session`.
- Found by the tests: a lock that niri starts has the environment of niri, not that of the shell. Without a usable GPU driver there, program
  and fallback both fail; the session stays locked, and the parent tries again every second.

## Reviewed at the end of M15 (#314)
- **A check has a limit of 60 s** (proposed, by Claude, for review). A PAM module that never returns kept the lock at "Checking..." for ever; the
  watchdog does not count a waiting check, and the fallback has no way out of it. The check is now refused at its limit, a new one can start, and the
  late answer of the old one is dropped, a grant too. 60 s is longer than the modules that wait for the user on purpose (a finger: 30 s).
- **The lock ended by the compositor after `locked`** (`finished`) stays as it is: E0520 and exit code 1, no fallback. The protocol sends it when the
  compositor has its own way to unlock, so a fallback would lock a session again that was just opened.
- **What is typed is ordinary memory** of the lock process until it ends; only the copy of the checker is wiped. It reaches no log and no answer.
- **`kachel-lock-test` opens a real session with a known password.** It is `publish = false`, not packaged, and says so in its first lines.

## A lock screen is on opaque black (after #314)
Found by the user: the screen flashed red on each unlock. The lock screen of the example bar fades out as a whole during `lock.linger`, its
surface became translucent, and niri draws a dark red (`CLEAR_COLOR_LOCKED`) behind the lock surfaces of a locked session.

- **Decided here (proposed, by Claude, for review):** the render side draws every lock surface on opaque black, whatever the program paints. So a
  fade goes to black on every compositor, and no lock program can make its surface translucent.
- **Test:** `a_screen_that_fades_out_fades_to_black_on_a_nested_niri`. It shows niri's red without the change. The black first frame is ARGB for it:
  after an XRGB one, niri ignores the alpha of the next shm buffers, so software rendering hid the defect.
