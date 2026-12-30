# The session lock

`kachel lock` runs the session lock (ADR 0117). Its screen is the built-in fallback: one colour on each output with a secret
field in the middle, which checks the password of the user and ends the run when the check is granted. Part 2a of #307 builds
only the headless form: `kachel lock --headless --fake lock=FILE`. The display lock, the PAM check and the restart come with
later parts of the ticket, so on a display the command refuses with E0010.

The package `kachel/lock` gives a program the two actions of a lock. `lock.screen(f)` shows the element that `f` gives on each
output, over everything, once per run: a second call gives the warning W0029 and shows nothing. `lock.check(password, callback)`
checks the password and calls the callback later with `Ok(())` for the right one and `Err(text)` for a refusal; a check while one
runs answers `Err("a check is running")`. Both are E0518 outside `kachel lock`, where they stop the program with a panic.

The fake of `--fake lock=FILE` is a JSON file with the accepted password and an optional `delay_ms`, the time of a check on the
fake clock: `{"password": "...", "delay_ms": 200}`. A file that cannot be read or is not of this shape is E0513; its message does
not repeat the file. The password is in no output, no log and no inspector answer. With a granted check the headless run ends
with exit code 0; a run that ends without a granted check exits with 1.

The lock has no hot reload: a change of the files does not restart a lock. A fallback that runs on a display (part 3 of #307)
will use the same program.
