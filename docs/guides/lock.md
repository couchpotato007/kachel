# The session lock

`kachel lock` locks the session: every monitor shows the lock screen, and only the password of the user opens the session again
(ADR 0117). The screen is the built-in fallback, one colour with one password field in the middle.

    kachel lock

Return checks the password. While the check runs the field takes no input; a wrong password is reported below the field, which
is empty again for the next try. An empty Return asks for a second one before it checks. After the right password the session is
open and the command ends with 0.

## What you can rely on

- The session is locked first, with a black screen, and the lock screen is loaded after that. Keys that are pressed before the
  field is there are lost.
- A monitor that is plugged in while the session is locked gets a lock screen too.
- Only a check that PAM grants opens the session. A crash, `kill` or an error of the lock leaves it locked: the compositor keeps
  the lock. A new `kachel lock` then takes over and asks for the password again.
- There is no inspector, no hot reload and no fake on a display, so nothing can read the password or accept another one. The
  password is in no output and no log.
- A second `kachel lock` while one holds ends with E0520 and changes nothing. So does a compositor without the protocol
  `ext_session_lock_manager_v1`; niri has it.
- logind's `LockedHint` is true while the session is locked and false after the unlock. Without logind the lock works the same.

## Setting it up

The PAM service is `kachel`; without a file for it, `login` is used. On NixOS add the service:

    security.pam.services.kachel = {};

When the password could not be checked, `kachel lock` ends with E0519 and **does not lock**: a session that nobody can open is
worse. So run it once by hand before you rely on it, also before a suspend.

In the configuration of niri a key starts it. `allow-when-locked` lets the same key start it again when the lock was killed:

    binds {
        Mod+Alt+L allow-when-locked=true { spawn "kachel" "lock"; }
    }

A shell starts it with `niri.spawn`, not with `std/proc`: a process of `std/proc` ends with the shell.

## The package `kachel/lock`

The fallback is a Kachel program, and `kachel/lock` gives such a program its two actions:

- `lock.screen(f)` shows the element that `f` gives for each output, over everything. It is called once per run; a second call
  gives the warning W0029 and shows nothing.
- `lock.check(password, callback)` checks the password and calls the callback later, with `Ok(())` for the right one and
  `Err(text)` for a refusal. One check runs at a time: another one meanwhile answers `Err("a check is running")`.

After a granted check the callback runs, and then the session is unlocked. There is no other way to unlock it. Outside `kachel
lock` both actions stop the program with E0518. A display shows only the fallback so far; a program of your own comes with #308.

## Without a display

`kachel lock --headless --fake lock=FILE` runs the same screen without a compositor, for tests and agents. The file names the
password that is accepted, and the time of a check on the fake clock (optional):

    {"password": "...", "delay_ms": 200}

A file that cannot be read or has another shape is E0513; the message does not repeat the file. The inspector works here and
shows a secret field without its text (`kachel doc guide inspector`). The run ends with 0 after a granted check, and with 1 when it
ends without one. On a display the options `--fake`, `--fake-log`, `--inspect-socket` and `--backend` are refused with E0010.
