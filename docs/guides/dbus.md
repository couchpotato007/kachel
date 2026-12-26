# D-Bus

`kachel/dbus` calls methods of services on the session bus and the system bus (ADR 0102). A call is asynchronous: its
callback runs later, as a handler, exactly once. Serving methods and signals come with the services of M13 that need them.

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

## Fakes and the real bus

A run connects to the bus at its first call: the session bus from `DBUS_SESSION_BUS_ADDRESS` (else `$XDG_RUNTIME_DIR/bus`),
the system bus from `DBUS_SYSTEM_BUS_ADDRESS` (else its socket). Nothing is started. A headless run, a run with a snapshot and
a run with any `--fake` do not connect: they need `--real dbus`, and without it a call is `Disconnected`.

`--fake dbus=FILE` answers the calls from a file of services, objects, interfaces and methods, each answering with values,
an error or nothing (it hangs until its limit). `--fake-log FILE` records each call as a line, in order, with its arguments.
`kachel render` and `kachel test` never connect unless they get `--real dbus`.
