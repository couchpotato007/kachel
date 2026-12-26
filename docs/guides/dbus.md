# D-Bus

`kachel/dbus` calls methods of services on the session bus and the system bus, reads their properties and names as sources,
and calls handlers for their signals (ADR 0102). A call is asynchronous: its callback runs later, as a handler, exactly once.
Serving methods and sending signals come with the services of M13 that need them.

## Calling a method

A `Target` names the bus, the service, the object and the interface; `call` sends the method with its arguments, and
`call_within` does the same with its own time limit (`call` allows 10 s). The callback gets `Ok(values)` with the values of
the answer, or `Err(error)`, where the error has the D-Bus name and a message.

```kachel check
import "kachel/dbus"

pub fn main()
  let target = {bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"}
  dbus.call(target, "Echo", [dbus.Str("x")], fn(r) print("answered") end)
  dbus.call_within(target, "Slow", [], 500ms, fn(r) print("answered") end)
end
```

Calls on one bus are sent in the order they are made; their answers come in any order.

A call is an action: it cannot be made in a binding or in a `derived` value (E0510).

## Values

`dbus.Value` is the D-Bus type of an argument or an answer, as a recursive enum: `Bool`, `Byte`, `Int16`, `UInt16`, `Int32`,
`UInt32`, `Int64`, `UInt64`, `Double`, `Str`, `Path`, `Signature`, `Array(signature, values)`, `Bytes`, `Dict(key, value,
entries)`, `Struct(values)`, `Variant(value)` and `Fd`. The signature of an empty array or dict is given, because it cannot be
read from its elements. `Value` has no `==`: read it with `get`, `unwrap` and the `as_*` functions, which look through
`Variant`s.

```kachel run
import "kachel/dbus"

pub fn main()
  let song = dbus.Dict("s", "v", [(dbus.Str("title"), dbus.Variant(dbus.Str("song"))), (dbus.Str("count"), dbus.Variant(dbus.Int32(4)))])
  match dbus.get(song, "title")
    Some(v) => print(dbus.as_string(v))
    None => print("none")
  end
  print(dbus.as_int(dbus.unwrap(dbus.Variant(dbus.Int32(4)))))
end
```

```output
Some("song")
Some(4)
```

An integer must fit its D-Bus type: `Byte 256` is `InvalidArgs` and nothing is sent. An incoming `UInt64` above the largest
`int` is the largest `int`. An array of bytes from a service is `Bytes`, which only services make; `dbus.bytes_len` gives
its length.

## Errors

A call that fails gives `Err` with the name and a message, never a panic:

- the error of the service itself, with its first string argument as the message;
- `org.freedesktop.DBus.Error.InvalidArgs` for a name that is not valid, a value that does not fit, or an argument that does
  not match its signature (the message says which argument);
- `NoReply` when the time limit passes, and an answer that comes later is dropped;
- `ServiceUnknown` when no service owns the name, and `Disconnected` when there is no bus or the connection is lost.

A property, a name or a signal match that cannot be made (its names are not valid, or the run has no bus) is not sent: the
warning `W0021` says why, and the program gets none, an empty list, or no call.

## Properties, names and signals

`dbus.property(target, name)` is a source of a property: `Some(value)` with the value of the property, without the `Variant`
around it, or `None` while it is not read yet, the service is not on the bus, or the object has no such property. The source
follows the service. A change that comes with the value shows it; a change that comes without one is read again. When the
service goes, the value is `None`, and when it returns it is read again. Reading a property never starts a service. Two reads
with the same arguments in one owner share one source.

`dbus.names(bus)` is a source of the well-known names on a bus, sorted, without the unique names such as `:1.5`. Empty when
there is no bus.

`dbus.on_signal(match, f)` is an action: from now on `f` is called as a handler with a `Signal` for each signal that matches.
The match names the bus, the service, the object path, the interface and the signal name; an empty string matches anything.
A `Signal` has the unique name of its sender, the path, the interface, the name and its arguments. The action lasts until the
program ends, so call it in `main`. Handlers of one signal run in the order of the calls; signals run in the order they arrive.

```kachel check
import "kachel/dbus"

fn target(): dbus.Target
  {bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"}
end

fn title(): string
  match dbus.property(target(), "Title")
    Some(v) => match dbus.as_string(v)
      Some(s) => s
      None => "not text"
    end
    None => "none"
  end
end

-- A property is a source: read in a `derived` value, it follows its service.
derived shown = title()

pub fn main()
  dbus.on_signal({bus = dbus.Session, service = "org.example.A", path = "", interface = "", name = "Changed"},
    fn(s) print("changed by {s.sender}") end)
  print("{shown} {len(dbus.names(dbus.Session))}")
end
```

A property and a name are sources, so they may be read in a binding or a `derived` value; `on_signal` is an action and is not
allowed there (E0510).

A source ends with the component or the `derived` value that reads it: when the last reader is gone, its match on the bus
ends too.

## Fakes and the real bus

A run connects to the bus at its first call: the session bus from `DBUS_SESSION_BUS_ADDRESS` (else `$XDG_RUNTIME_DIR/bus`),
the system bus from `DBUS_SYSTEM_BUS_ADDRESS` (else its socket). Nothing is started. A headless run, a run with a snapshot and
a run with any `--fake` do not connect: they need `--real dbus`, and without it a call is `Disconnected`.

`--fake dbus=FILE` answers the calls from a file of services, objects, interfaces and methods, each answering with values,
an error or nothing (it hangs until its limit). A service may have `"running": false` (it is not on the bus at the start), and
an interface may have `"properties": {"Title": {"Str": "x"}}`. The file's `"events"` happen on the loop's clock, each at its
`after_ms` from the start of the run, with exactly one of: `"signal": {service, path, interface, name, args}`, `"set":
{service, path, interface, name, value}` (the property changes and the change is announced), `"start": "SERVICE"` and
`"stop": "SERVICE"`. A signal or a set of a service that is not running does nothing; a stopped service keeps its property
values for its return. A signal is sent by the unique name `:1.N`, where N is the place of its service among the services of
the file, sorted by name, from 1. `--fake-log FILE` records each call as a line, in order, with its arguments, and each watch
that begins (`DbusWatch`) and ends (`DbusUnwatch`) with its kind and names.

The real bus answers the sources too. A property is read when its service is on the bus: its `Get` goes to the unique name that
owns the service, and a service that is not on the bus is never started by a read. A property that its service changes with a
value shows that value; one that is announced without it (invalidated) is read again. A property whose service does not
announce its changes keeps the value it was read with until the next change, the next read, or the service's end. A read
that fails (no such property, or an error of the service) is `None`, and the run goes on. Each source makes its matches on
the bus once, however many readers it has; when the last reader is gone, the matches end (`RemoveMatch`).

A connection that is lost (the bus ends, or the daemon restarts) gives `None` to every property and empty names. It stays
lost until the next call or watch makes a new connection; then every open source makes its matches and reads again. Nothing
reconnects by a timer.

A bus that cannot be reached (no address is set, or its socket is not there) gives `W0021` once per bus, with the error of
the connection and the address it tried. The sources of that bus are `None`, or empty for the names, and the run goes on.

`kachel render` and `kachel test` never connect unless they get `--real dbus`. A run that keeps a source or a match open
waits for it, as it waits for a followed file, and its output is written before it waits.

## Making a package from an interface (`kachel dbus`)

`kachel dbus FILE.xml` reads the XML description of one interface (the introspection data of a service) and prints a Kachel
package; `--out FILE.kl` writes it instead, over an old one. `kachel dbus --service NAME --path PATH` asks the service on the
session bus for its description, and `--system` asks the system bus. A file with more than one interface needs `--interface NAME`;
the standard `org.freedesktop.DBus.*` interfaces are left out. The package is meant to be checked in: make it again when the
interface changes, and do not edit it.

The package has `pub type Object = {bus, service, path}`, and then:

- a function per method, an action: `name(object, args..., callback)`, where `callback` gets `Ok(values)` or `Err(error)`;
- a function per readable property, a source: `name(object)` is `Option[T]`, as `property` is;
- a setter per writable property: `set_name(object, value, callback)`;
- a function per signal, an action that lasts until the program ends: `on_name(object, f)`, with `f` called with each signal.

An empty `service` or `path` in the `Object` matches any, as in `on_signal`. `kachel check` of a project that uses the package
needs no bus.

The types are: `b` `bool`; the integer types `int`; `d` `float`; `s`, `o` and `g` `string`; `ay` `Bytes`; `aX` a list of X; a
struct a tuple of its fields (a struct of one field is that field); `v`, `h`, a dict, and a type deeper than 8 levels `dbus.Value`.
Several out-arguments are a tuple, none is `()`. The values go out with their exact D-Bus types.

The names are snake case: `CanGoNext` is `can_go_next`, `HTTPUrl` is `http_url`. A name that is a keyword, a built-in or taken
gets a suffix (`_method`, `_property`, `_setter`, `_signal`, or `_arg` for an argument), and then a number from 2 if that is taken
as well. Every function has its D-Bus name in its doc comment.

```
kachel dbus org.mpris.MediaPlayer2.Player.xml --out mpris_player/mpris_player.kl
```

The errors: E0044 when the XML is not well formed, or a name or a type is not allowed (the place is given); E0010 when the
interface is missing or there are several (the list is given); E0045 when the service gives no description (the D-Bus error is
given).
