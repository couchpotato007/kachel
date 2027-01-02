# Keyboard (`kachel/keyboard`)

`kachel/keyboard` reads the Caps Lock light of the keyboards (ADR 0121, #354). The light is read from the kernel's LEDs in
`/sys/class/leds` (the `::capslock` ones), which any user may read, so no rights and no helper program are needed. The keyboard
layouts are a part of `kachel/niri` (see the niri section of the services guide).

## The light

```kachel check
import "kachel/keyboard"

pub fn main()
  match keyboard.caps_lock()
    Some(true) => print("Caps Lock is on")
    Some(false) => print("Caps Lock is off")
    None => print("no keyboard reports Caps Lock")
  end
end
```

`caps_lock()` is `Some(true)` when the light of any keyboard is on, `Some(false)` when keyboards report it and it is off, and `None`
when no keyboard reports a Caps Lock light, and on a machine without keyboards. Several keyboards are one light: it is on when any of them is.
A keyboard that is plugged in or out is found within 2 s.

## Following it

The light is not polled by itself. A binding that reads `keyboard.caps_lock()`, or a `shell.on_change` that does, follows it: then a thread
reads the LEDs every 150 ms, and the program is told at once when the value changes. When the last reader goes, the thread ends, so a
program that does not show the light costs nothing. A program that reads it once, in `main`, gets the value of that moment.

```kachel check
import "kachel/keyboard"
import "std/option"

pub fn main()
  let light = keyboard.caps_lock()
  print("at start: {option.unwrap_or(light, false)}")
end
```

## Testing

`--fake keyboard=FILE` gives a run a light that the file says: `{"caps_lock": true}`, and a file may script changes with `events`,
each `{"after_ms": 500, "caps_lock": false}` (a missing or `null` light is a machine without one). A headless run without a fake reads
nothing. A run that is not headless, such as the shell, reads the LEDs of the machine. The directory of the LEDs can be replaced by
`KACHEL_LEDS_DIR` for a test, with one directory per LED, each with a `brightness` file.

A broken LED (a `brightness` that is not a number) is not counted. If the system refuses the thread, the warning `W0033` gives the
reason, and the light stays as it was.

## What is not checked on real hardware

The tests run on the fake and on stand-in files. Not checked on real hardware: the Caps Lock light of a real keyboard, and a keyboard that is
plugged in or taken away.
