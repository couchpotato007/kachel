# The session lock

`kachel lock` locks the session: every monitor shows the lock screen, and only the password of the user opens the session again
(ADR 0117). With a directory it shows the Kachel program in it; without one it shows the built-in fallback, one colour with one
password field in the middle.

    kachel lock
    kachel lock ~/.config/kachel/lock

In the fallback Return checks the password. While the check runs the field takes no input; a wrong password is reported below the field, which
is empty again for the next try. An empty Return asks for a second one before it checks. After the right password the session is
open and the command ends with 0.

## What you can rely on

- The session is locked first, with a black screen, and the lock screen is loaded after that. The keys that are pressed meanwhile
  (at most 256) are kept, and the field with `autofocus` gets them with the first frame, Return included.
- A program with an error (a missing file, a type error) does not keep you out: the errors are printed, and the fallback is
  shown instead.
- A program that fails while it runs gives way to the fallback too, and the session is never open in between; see
  "When the program fails".
- A monitor that is plugged in while the session is locked gets a lock screen too.
- Only a check that PAM grants opens the session. A crash, `kill` or an error of the lock leaves it locked: the compositor keeps
  the lock, and the parent process of `kachel lock` starts the fallback about a second later.
- There is no inspector, no hot reload and no fake on a display, so nothing can read the password or accept another one. The
  password is in no output and no log.
- A password check that gives no answer in 60 s is refused, and you can type again. The time is for PAM modules that wait for a
  network or a device.
- A second `kachel lock` while one holds ends with E0520 and changes nothing. So does a compositor without the protocol
  `ext_session_lock_manager_v1`; niri has it.
- logind's `LockedHint` is true while the session is locked and false after the unlock. Without logind the lock works the same.

## Setting it up

The PAM service is `kachel`; without a file for it, `login` is used. On NixOS add the service:

    security.pam.services.kachel = {};

When the password could not be checked, `kachel lock` ends with E0519 and **does not lock**: a session that nobody can open is
worse. So run it once by hand before you rely on it, also before a suspend.

In the configuration of niri a key starts it. `allow-when-locked` lets the same key start it again when both of its processes
were killed:

    binds {
        Mod+Alt+L allow-when-locked=true { spawn "kachel" "lock"; }
    }

With `spawn "kachel" "lock" "/home/me/bar/lock"` the key shows a lock program. The key works also while no shell runs.

## Locking from a shell

`lock.start(program)` of `kachel/lock` starts the lock from a shell. niri starts the process, so the lock stays when the shell is
reloaded, crashes or ends; a process of `std/proc` ends with the shell. The program is a directory, relative to the project or
with `~/`; `""` is the fallback. It is the same `kachel` that runs the shell. The action does not wait and reports nothing: read
`LockedHint` of logind to know that the session is locked. Do not ask it before you lock: a second lock is refused
harmlessly (E0520), and a stale answer would leave the session open.

The sample bar (`examples/bar/session/session.kl`, lock screen in `examples/bar/lock`) locks in four ways:

- the button "Lock" of its control center;
- `kachel call session lock`, for a script or a key;
- `loginctl lock-session`: it follows the `Lock` signal of the user's session, whose path logind gives for `GetSession("auto")`,
  also when the shell is a user service. `Unlock` is ignored: only the password opens the session;
- the key of niri above, which needs no shell and is the safest one.

When the session is not locked 5 s after the start, the bar shows an urgent notification.

## Before a suspend

A shell can lock the session before the computer sleeps, also when the lid is closed (ADR 0118). It holds a *delay* of logind: a
descriptor that `Inhibit` answers (`kachel doc guide dbus`). At the signal `PrepareForSleep(true)` it starts the lock, and when
`LockedHint` is true it releases the delay, and the computer sleeps. After waking, `PrepareForSleep(false)`, it takes a new one.

The sample bar has this as a package (`examples/bar/sleep/sleep.kl`), switched on by "Lock on suspend" in its settings; it is off by
default. Two limits:

- logind waits for a limited time, 5 s by default (`InhibitDelayMaxSec` in `logind.conf`). A lock that is slower is overtaken; the bar
  tells it after waking.
- It needs the running shell. A hot reload closes the delay, and the new run takes one at once. A suspend in just that moment, or while
  logind refuses the delay, starts the lock but does not wait for it.

## The package `kachel/lock`

`kachel/lock` gives a lock program three actions (and a shell `start`, see above). The fallback is such a program too:

- `lock.screen(f)` shows the element that `f` gives for each output, over everything. It is called once per run; a second call
  gives the warning W0029 and shows nothing.
- `lock.check(password, callback)` checks the password and calls the callback later, with `Ok(())` for the right one and
  `Err(text)` for a refusal. One check runs at a time: another one meanwhile answers `Err("a check is running")`.
- `lock.linger(time)` keeps the lock screen for `time` after a granted check, at most one second, so that a leaving motion is
  seen. It is called in the callback of the check.

After a granted check the callback runs, and then the session is unlocked, at once or after the linger. There is no other way to
unlock it. Outside `kachel lock` these three actions stop the program with E0518.

A whole program, `main.kl` in the directory. Text, pictures, shaders, motion, time and the services work as in a shell; popups,
panels and windows are not shown on a lock screen:

```kachel check
import "kachel/lock"

import "std/time"

state typed = ""
state checking = false
state leaving = false
state refusal = ""

fn submit(t: string)
  if not checking and not leaving then
    checking = true
    refusal = ""
    lock.check(t, fn(r)
      checking = false
      typed = ""
      match r
        Ok(_) => do
          leaving = true
          lock.linger(300ms)
        end
        Err(text) => do refusal = text end
      end
    end)
  end
end

component Screen({output})
  Column { id = "lock-{output}", align = Center, justify = Center, gap = 12px,
    paint = [Fill(#202830)], opacity = if leaving then 0.0 else 1.0 end ~ Ease(300ms),
    Text { size = 40px, color = #d8dee9, text = time.format(time.now(1s), "%H:%M") },
    TextField { autofocus = true, secret = true, color = #eceff4, paint = [Fill(#2e3742)], radius = 6px, padding = 8px,
      width = 240px, text = typed,
      on_change = fn(t) typed = t end,
      on_submit = fn(t) submit(t) end },
    Text { size = 13px, color = #d8dee9, text = if checking then "Checking..." else refusal end } }
end

pub fn main()
  lock.screen(fn(o) Screen { output = o.name } end)
end
```

Give the field `secret = true`: without it the password is readable on the screen. The motion fades to black, not to the windows:
the compositor shows them only after the unlock.

## When the program fails

**Ctrl+Alt+Escape** replaces the program by the fallback: for a program that has no password field, or one that you cannot use.
The program cannot take this key chord. The fallback also takes over by itself when

- the program has errors, or `main` or a component panics;
- the program ends without a lock screen;
- it shows nothing for 5 s, or does not answer for 5 s (a handler that loops);
- its process crashes or is killed.

A panic in a handler or a timer does not end the program: it is printed, and the lock screen stays. The fallback starts empty: it
gets no state of the program, and a check that was running is dropped, so type the password again. The reason is on stderr as the
warning W0030, never on the screen; `lock.status` has it as `fallback`.

## Without a display

`kachel lock [DIR] --headless --fake lock=FILE` runs the same screen without a compositor, for tests and agents. The file names the
password that is accepted, and the time of a check on the fake clock (optional):

    {"password": "...", "delay_ms": 200}

A file that cannot be read or has another shape is E0513; the message does not repeat the file. The inspector works here and
shows a secret field without its text (`kachel doc guide inspector`). The run ends with 0 after a granted check, and with 1 when it
ends without one. A panic or the key chord brings the fallback here too; the two limits of 5 s are only for a display. There the options `--fake`, `--fake-log`, `--inspect-socket` and `--backend` are refused with E0010.
