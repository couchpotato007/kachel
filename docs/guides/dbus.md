# D-Bus

`kachel/dbus` calls methods of services on the session bus and the system bus, reads their properties and names as sources,
and calls handlers for their signals (ADR 0102). A call is asynchronous: its callback runs later, as a handler, exactly once.
The shell can also own a name and serve objects itself, so that other programs call it (see "Serving").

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

`dbus.Value` is the D-Bus type of an argument or an answer, as a recursive enum: `Bool`, `Byte`, `Int16`, `UInt16`,
`Int32`, `UInt32`, `Int64`, `UInt64`, `Double`, `Str`, `Path`, `Signature`, `Array(signature, values)`, `Bytes`,
`Dict(key, value, entries)`, `Struct(values)`, `Variant(value)` and `Fd`, the descriptor of an answer (see Holding a
descriptor). The signature of an empty array or dict is given, because it cannot be read from its elements. `Value` has
no `==`: read it with `get`, `unwrap` and the `as_*` functions, which look through `Variant`s.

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
`int` is the largest `int`. An array of bytes (`ay`) is `Bytes`: a service makes it, or `dbus.bytes_of` makes it from a text.
`dbus.bytes_len` gives its length, and `dbus.text_of` gives its text when the bytes are UTF-8 (`None` when they are not, such
as a Wi-Fi name that is not UTF-8: no lossy form).
`dbus.address_text` gives the text of an address in `Bytes`: 4 bytes are IPv4 (`192.168.1.5`), 16 bytes IPv6 (`::1`), and any
other length is `None`.

```kachel run
import "kachel/dbus"

pub fn main()
  let name = dbus.bytes_of("Café")
  print(dbus.bytes_len(name))
  match dbus.text_of(name)
    Some(s) => print(s)
    None => print("not text")
  end
end
```

```output
5
Café
```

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

## Serving

`dbus.own(name)` asks the session bus for a well-known name, and `dbus.serve(path, interface)` serves an interface at an
object path, so that other programs can call its methods, read its properties and receive its signals. The handler of a
method is a handler of the program: it runs in the order the calls arrive, and it may write state and make actions. Both
are actions, called in `main`. `dbus.owns(name)` tells whether the shell owns the name now.

```kachel check
import "kachel/dbus"

state count = 0

-- Counts the calls. Each call sets the property `Count` and emits `Ticked`, then answers the new count.
fn tick(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  count = count + 1
  dbus.set_property("/org/example/Counter", "org.example.Counter", "Count", dbus.Int32(count))
  dbus.emit("/org/example/Counter", "org.example.Counter", "Ticked", [dbus.Int32(count)])
  print("count {count}")
  Ok([dbus.Int32(count)])
end

pub fn main()
  dbus.own("org.example.Counter")
  dbus.serve("/org/example/Counter", {name = "org.example.Counter",
    methods = [{name = "Tick", takes = [], gives = [("count", "i")], handle = tick}],
    properties = [{name = "Count", value = dbus.Int32(0)}],
    signals = [{name = "Ticked", args = [("count", "i")]}]})
end
```

The example runs with the fake D-Bus. The clock ends the run after two seconds, and the fake makes the calls of other
programs, here two `Tick` calls, a read and a `Set` of the property, and a call of a name that the shell does not own:

```sh
kachel run counter.kl --fake time=clock.json --fake dbus=dbus.json --fake-log log.txt
```

```json
{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:02Z"}
```

```json
{"services": {},
 "events": [
  {"after_ms": 100, "call": {"service": "org.example.Counter", "path": "/org/example/Counter", "interface": "org.example.Counter", "method": "Tick"}},
  {"after_ms": 200, "call": {"service": "org.example.Counter", "path": "/org/example/Counter", "interface": "org.example.Counter", "method": "Tick"}},
  {"after_ms": 300, "call": {"service": "org.example.Counter", "path": "/org/example/Counter", "interface": "org.freedesktop.DBus.Properties", "method": "Get", "args": [{"Str": "org.example.Counter"}, {"Str": "Count"}]}},
  {"after_ms": 400, "call": {"service": "org.example.Counter", "path": "/org/example/Counter", "interface": "org.freedesktop.DBus.Properties", "method": "Set", "args": [{"Str": "org.example.Counter"}, {"Str": "Count"}, {"Variant": {"Int32": 9}}]}},
  {"after_ms": 500, "call": {"service": "org.example.Counter", "path": "/org/example/Counter", "interface": "org.example.Counter", "method": "Nope"}},
  {"after_ms": 600, "call": {"service": "org.example.Gone", "path": "/org/example/Counter", "interface": "org.example.Counter", "method": "Tick"}}
 ]}
```

Its output and its fake log (`--fake-log`, one line for each thing the shell sends, in order):

```output
count 1
count 2
```

```text
{"DbusOwn":{"name":"org.example.Counter","state":"owned"}}
{"DbusServe":{"path":"/org/example/Counter","interface":"org.example.Counter"}}
{"DbusEmit":{"path":"/org/example/Counter","interface":"org.freedesktop.DBus.Properties","name":"PropertiesChanged","args":[{"Str":"org.example.Counter"},{"Dict":["s","v",[[{"Str":"Count"},{"Variant":{"Int32":1}}]]]},{"Array":["s",[]]}]}}
{"DbusEmit":{"path":"/org/example/Counter","interface":"org.example.Counter","name":"Ticked","args":[{"Int32":1}]}}
{"DbusReply":{"sender":":1.100","path":"/org/example/Counter","interface":"org.example.Counter","method":"Tick","values":[{"Int32":1}]}}
{"DbusEmit":{"path":"/org/example/Counter","interface":"org.freedesktop.DBus.Properties","name":"PropertiesChanged","args":[{"Str":"org.example.Counter"},{"Dict":["s","v",[[{"Str":"Count"},{"Variant":{"Int32":2}}]]]},{"Array":["s",[]]}]}}
{"DbusEmit":{"path":"/org/example/Counter","interface":"org.example.Counter","name":"Ticked","args":[{"Int32":2}]}}
{"DbusReply":{"sender":":1.100","path":"/org/example/Counter","interface":"org.example.Counter","method":"Tick","values":[{"Int32":2}]}}
{"DbusReply":{"sender":":1.100","path":"/org/example/Counter","interface":"org.freedesktop.DBus.Properties","method":"Get","values":[{"Variant":{"Int32":2}}]}}
{"DbusReply":{"sender":":1.100","path":"/org/example/Counter","interface":"org.freedesktop.DBus.Properties","method":"Set","error":{"name":"org.freedesktop.DBus.Error.PropertyReadOnly","message":"the property `Count` of `org.example.Counter` is read-only"}}}
{"DbusReply":{"sender":":1.100","path":"/org/example/Counter","interface":"org.example.Counter","method":"Nope","error":{"name":"org.freedesktop.DBus.Error.UnknownMethod","message":"`org.example.Counter` has no method `Nope`"}}}
{"DbusReply":{"sender":":1.100","path":"/org/example/Counter","interface":"org.example.Counter","method":"Tick","error":{"name":"org.freedesktop.DBus.Error.ServiceUnknown","message":"the name `org.example.Gone` has no owner"}}}
```

The answer of a method is the return value of its handler: `Ok(values)` is the reply, with one value for each `gives`
entry, and `Err({name, message})` is a D-Bus error with that name. An error without a name is
`org.freedesktop.DBus.Error.Failed`. The caller gets the standard errors itself, without a handler: `UnknownObject` (no
served object at the path), `UnknownInterface`, `UnknownMethod`, `InvalidArgs` (the arguments do not have the signature
of `takes`; the message names both), `UnknownProperty`, `PropertyReadOnly` (any `Set`), and `InconsistentMessage` when
the handler's values do not fit `gives`. A call without an interface finds the method by its name in the interfaces of
the path, in the order they were served.

A handler that panics is reported on stderr, its caller gets `Failed`, and the shell goes on with the next call. The run
exits with 101 at its end, as after any panic.

Other programs cannot set a property: the program sets it with `set_property`, and an equal value changes nothing. A new
value is kept and `PropertiesChanged` is sent. `emit` sends a signal that the served interface declares, with arguments
of the declared types. A `set_property` or an `emit` that does not fit, names what is not declared, or is at an object
that is not served, is not sent and gives W0023, which names the path, the interface, the member and the reason.

`serve` is all or nothing. A name, a path or a type that is not valid, or two methods with one name, gives W0021, and
then the object is not served and what was served before at that path stays. W0021 also says when the name cannot be
owned, and when there is no session bus. `own` of a name that another program owns is not refused: the shell waits in
the queue of the bus and takes the name over when the other program lets go (W0022, once for each wait; `owns` is false
until then). In the fake, `stop` of that program's service is the hand-over. A name that is wanted by a second run of
the program waits in the same way: give the second run a name of its own, or wait on purpose.

Without any code of the program, the shell answers `org.freedesktop.DBus.Introspectable.Introspect` (the XML of the
served interfaces and of the standard ones, and of the objects below the path's parents),
`org.freedesktop.DBus.Peer.Ping` and `GetMachineId`, and `org.freedesktop.DBus.Properties` `Get` and `GetAll`. These
answers are the same on the system bus for an object served there.

### On the system bus

`dbus.serve_on(bus, path, interface, later)` serves the object on `dbus.Session` or on `dbus.System` (`dbus.serve` is
`serve_on(dbus.Session, path, interface, [])`). `dbus.set_property_on` and `dbus.emit_on` take the bus too. An object on the
system bus has no name: the shell does not own a name there, so no policy of the system is needed. Other programs reach the
object by the unique name of the shell, such as `:1.42`. The other program learns that name from the sender of the call with
which the shell registers the object, as with a `Register` call of a service, and then calls back the object by that name. Who may call the object is
decided by the policy of the system bus. The connection to the system bus is made when the object is served. A system bus that
cannot be reached is W0021, once for the run; the object stays served, and its calls come once a call or a watch makes
the connection.

A lost connection gives the shell a new unique name, and the old one is gone. The shell makes its connection again at its
next call or watch on the system bus, not at the object's own request. The
service must register the object again when it comes back.

### Answering later

A method that is listed in `later` of `serve_on` answers when its handler says so, not when the handler returns. The handler
gets the call and `answer`, a function that answers the call once, with `Ok(values)` or `Err({name, message})`. It may call
`answer` at once, or keep `answer` in a `state` and call it later, from a click or a timer:

```kachel check
import "kachel/dbus"
import "std/time"

-- Asks before it answers: the answer is kept, and a timer sends it 200 ms later.
fn confirm(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  print("asked by {call.sender}")
  time.after(200ms, fn() answer(Ok([dbus.Bool(true)])) end)
end

-- Answers at once.
fn ping(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  answer(Ok([dbus.Bool(false)]))
end

pub fn main()
  dbus.own("org.example.Agent")
  dbus.serve_on(dbus.Session, "/org/example/Agent", {name = "org.example.Agent", methods = [], properties = [], signals = []},
    [{name = "Confirm", takes = [], gives = [("ok", "b")], handle = confirm},
     {name = "Ping", takes = [], gives = [("ok", "b")], handle = ping}])
end
```

The example runs with the fake D-Bus. Its file has two calls: `Confirm`, which is answered 200 ms after it is made, and
`Ping`, which is answered at once. The log has one line for each thing the shell sends, in order:

```json
{"services": {},
 "events": [
  {"after_ms": 100, "call": {"service": "org.example.Agent", "path": "/org/example/Agent", "interface": "org.example.Agent", "method": "Confirm"}},
  {"after_ms": 150, "call": {"service": "org.example.Agent", "path": "/org/example/Agent", "interface": "org.example.Agent", "method": "Ping"}}
 ]}
```

```sh
kachel run agent.kl --fake time=clock.json --fake dbus=dbus.json --fake-log log.txt
```

```text
{"DbusOwn":{"name":"org.example.Agent","state":"owned"}}
{"DbusServe":{"path":"/org/example/Agent","interface":"org.example.Agent"}}
{"DbusOpen":{"sender":":1.100","path":"/org/example/Agent","interface":"org.example.Agent","method":"Confirm"}}
{"DbusReply":{"sender":":1.100","path":"/org/example/Agent","interface":"org.example.Agent","method":"Ping","values":[{"Bool":false}]}}
{"DbusReply":{"sender":":1.100","path":"/org/example/Agent","interface":"org.example.Agent","method":"Confirm","values":[{"Bool":true}]}}
```

`DbusOpen` is written when the handler of a later method returns without having answered: the call waits. The answer
that comes later is an ordinary `DbusReply`. The rules are these:

- A second answer of a call is ignored, with W0023 (`a second answer of a call is ignored`); the first one was sent.
- When a handler panics before it answers, its caller gets `org.freedesktop.DBus.Error.Failed`, as any panicking handler does. A panic
  after the answer changes nothing.
- A call that is never answered stays open. A bus holds at most 1000 open calls: a call over that limit gets
  `org.freedesktop.DBus.Error.LimitsExceeded`.
- A caller that has gone gets nothing: the answer is sent and the bus drops it. The run goes on without a warning.
- A reload of the edited source answers each open call with `org.freedesktop.DBus.Error.Failed` and the message `the shell
  was reloaded before it answered`, before the new program starts. The new program does not get that call. A change to
  compiled code (ADR 0110) keeps the open calls, and an `answer` kept in a `state` goes on working.

On a hot reload the names that the new program owns again are kept, and the others are released. A call that arrives
during the reload is held and answered once, by the new program. The callbacks of calls that are still open at a hot
reload of an edited source belong to the old program and are not called; a change to compiled code (ADR 0110) keeps
them. The fake logs the names with `DbusOwn` (`owned` or `waiting`, again when a name is handed over), each served
interface with `DbusServe` (once it is accepted), each answer with `DbusReply` (its sender, path, interface, method, and
its values or its `error`), each signal and property change with `DbusEmit` (`PropertiesChanged` too), and each name
that is released with `DbusRelease`. A descriptor that a program holds is logged as `DbusHoldFd` and `DbusReleaseFd`
too, with the call that answered it (see Holding a descriptor).

The fake's `"call"` event is a call of another program to the shell: `{"after_ms": N, "call": {service, path, method,
...}}`, with `interface` and `args` optional and `sender` `:1.100` by default. The shell answers it when it owns
`service`, and otherwise with `org.freedesktop.DBus.Error.ServiceUnknown`. With `"bus": "system"` the call names no
`service` and reaches the object that the shell serves on the system bus; a `service` given there is `ServiceUnknown`.
The log lines of the system bus start with `"bus":"System"`, and the lines of the session bus are the same as before.

## Serving an interface from its description (`kachel dbus --serve`)

`kachel dbus --serve FILE.xml` (or `--service NAME --path PATH`, the inputs of "Making a package" below) writes the
serving side of an interface instead of the client side. It is a file of its own that is checked in, and it has:

- `pub type Handlers`: a field per method, named as the method in snake case (`HTTPUrl` is `http_url`). Each handler
  gets the sender of the call first, then the arguments, and returns `Ok` with the values of the answer, or
  `Err(error)`. A method without an answer returns `Ok(())`.
- `pub type Properties`: the first value of each readable property; a write-only one is left out. It is not there when
  the interface has no properties, and then `serve` takes no `properties` argument. `Handlers` is left out the same way.
- `pub fn serve(path, handlers, properties)`: serves the interface at an object path. Call it in `main`, and call
  `own` for the name yourself.
- `pub fn set_NAME(path, value)`, per property: sends `PropertiesChanged` with the new value.
- `pub fn emit_NAME(path, args...)`, per signal: sends the signal.

The doc comment of each field names the D-Bus member and its arguments. Every function is an action, so it is not
allowed in a binding or a `derived` value (E0510).

The interface `org.example.Counter` has the method `Add` (two `int` in, the sum out), the method `Reset` (no arguments,
no answer) and the property `Count` (`u`). The program serves it like this:

```
import "kachel/dbus"
import "counter"

-- Answers with the sum: `Ok` is the reply of the method.
fn add(sender: string, a: int, b: int): Result[int, dbus.Error]
  Ok(a + b)
end

-- Refuses the call: the caller gets the D-Bus error with this name and the message.
fn reset(sender: string): Result[(), dbus.Error]
  Err({name = "org.example.Counter.Locked", message = "reset is locked"})
end

pub fn main()
  dbus.own("org.example.Counter")
  counter.serve("/org/example/Counter", {add = add, reset = reset}, {count = 0})
end
```

A caller of `Add` gets the sum; a caller of `Reset` gets `org.example.Counter.Locked`. The standard errors
(`UnknownMethod`, `InvalidArgs`, `PropertyReadOnly` and the others above) are answered by the shell, and a handler that
panics gives `Failed`.

## Holding a descriptor

An answer may carry a file descriptor: logind's `Inhibit` answers one, and the delay lasts as long as the program holds it. The
program cannot read, write or send the descriptor. The answer gives it an `Fd` value, whose number means nothing to the program,
and the program can hold the descriptor or release it:

- `dbus.hold(value)` is an action, in a callback or in a function that a callback calls. It holds the descriptor that the value
  names, also inside `Variant`s, and returns true when it is held now. It returns false for any other value, for a descriptor
  that is closed already, and for `Fd(0)`, which properties, signals and the calls of other programs carry. Holding twice holds
  it once.
- `dbus.release(value)` is an action that closes a held descriptor. For any other value nothing happens, so a second release
  does nothing.

A descriptor that is not held is closed when its callback has ended, also when the callback panics. A held one stays open after
the callback, until it is released, until a hot reload of the edited source closes it, or until the process ends. A change to
compiled code (ADR 0110) keeps it. The shell holds a duplicate that is close-on-exec, so a child of `std/proc` does not inherit
it, and a release ends a delay that the child would otherwise keep.

```kachel check
import "kachel/dbus"
import "std/time"

-- Asks logind to delay a suspend. logind answers with a descriptor: the callback holds it, so the delay lasts until
-- `release` closes it, here 5 s later.
state inhibitor = dbus.Fd(0)

fn first(r: Result[[dbus.Value], dbus.Error]): dbus.Value
  match r
    Ok(values) => if len(values) > 0 then values[0] else dbus.Fd(0) end
    Err(error) => dbus.Fd(0)
  end
end

fn release(): ()
  dbus.release(inhibitor)
  print("released")
end

pub fn main()
  dbus.call({bus = dbus.System, service = "org.freedesktop.login1", path = "/org/freedesktop/login1", interface = "org.freedesktop.login1.Manager"},
    "Inhibit", [dbus.Str("sleep"), dbus.Str("kachel"), dbus.Str("holding"), dbus.Str("delay")],
    fn(r)
      inhibitor = first(r)
      if dbus.hold(inhibitor) then print("delay held") else print("no descriptor") end
    end)
  time.after(5000ms, fn() release() end)
end
```

The example runs with the fake D-Bus. Its file has one service on the system bus, whose `Inhibit` answers a descriptor (`Fd(0)`, the
number in the file means nothing): `{"bus": "system", "objects": {"/org/freedesktop/login1": {"org.freedesktop.login1.Manager":
{"methods": {"Inhibit": {"answer": [{"Fd": 0}]}}}}}}`. Run with the clock of the run and the log:

```sh
kachel run inhibit.kl --fake time=clock.json --fake dbus=dbus.json --fake-log log.txt
```

```text
delay held
released
```

The log has the call, the hold and the release, in order. `DbusHoldFd` and `DbusReleaseFd` name the call that answered the
descriptor, with its bus, service, path, interface and method, as `DbusCall` does without its arguments:

```text
{"DbusCall":{"bus":"system","service":"org.freedesktop.login1","path":"/org/freedesktop/login1","interface":"org.freedesktop.login1.Manager","method":"Inhibit","args":[{"Str":"sleep"},{"Str":"kachel"},{"Str":"holding"},{"Str":"delay"}]}}
{"DbusHoldFd":{"bus":"system","service":"org.freedesktop.login1","path":"/org/freedesktop/login1","interface":"org.freedesktop.login1.Manager","method":"Inhibit"}}
{"DbusReleaseFd":{"bus":"system","service":"org.freedesktop.login1","path":"/org/freedesktop/login1","interface":"org.freedesktop.login1.Manager","method":"Inhibit"}}
```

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

A real service answers `org.freedesktop.DBus.Properties.Get` and `GetAll` from its properties, and so does the fake, when the file
does not declare these methods itself (a declared method wins): `Get` gives the value of a declared property as a variant,
`GetAll` one dictionary of all of them, both with the values that the `set` events have given. An interface or a property that
the object does not have is the error of a real service (`UnknownInterface`, `UnknownProperty`). A fake player keeps
its track in such properties (the golden case `inspect/bar_media`), so a `set` of its `Metadata` is seen by the next `GetAll`.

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

### A fake file, step by step

The file of `--fake dbus=FILE` is one JSON object. The smallest one that answers a call is a service, with its bus, its object,
its interface and the method:

```json fake=dbus
{"services": {"org.example.A": {"bus": "session", "objects": {"/org/example/A": {
  "org.example.Iface": {
    "properties": {"Title": {"Str": "first"}},
    "methods": {
      "Echo": {"answer": [{"Str": "x"}]},
      "Blob": {"answer": [{"Bytes": "AQID"}]},
      "Refuse": {"error": {"name": "org.example.A.Refused", "message": "not now"}},
      "Hang": {"hangs": true}
    }
  },
  "org.freedesktop.DBus.Properties": {"methods": {"Set": {"answer": []}}}
}}}}}
```

```kachel run fake=dbus
import "kachel/dbus"

pub fn main()
  let target = {bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"}
  dbus.call(target, "Echo", [], fn(r) print("echo answered") end)
end
```

```output
echo answered
```

- `services` names the services; each has a `bus` (`session`, or `system`; `session` when left out) and its `objects`, by path.
  An object has its interfaces by name, and an interface has `methods` and `properties`.
- A method has exactly one of `answer` (the values), `error` (`name` and `message`, the message is optional) and `hangs: true`,
  which never answers. `after_ms` delays an answer or an error on the loop's clock; a method that hangs has no `after_ms`.
- Values are written as `json.encode` tags them: `{"Str": "x"}`, `{"Int32": 4}`. Bytes are standard base64 with padding, so
  `{"Bytes": "AQID"}` is the three bytes 1, 2 and 3.
- A call never changes a property: only a `set` event of `events` does. `Properties.Get` and `GetAll` are answered from the
  properties by themselves, but `Properties.Set` is answered only when the interface `org.freedesktop.DBus.Properties` of the
  object has its own method `Set`, as above.
- With `--inspect-socket` the clock stands still until the inspector sends `clock.advance`, so an answer with `after_ms` waits
  for it (`inspector` guide).
- `--fake-log` writes the calls that the shell makes as `DbusCall`. `DbusReply` is logged only for the answers to calls of other
  programs to the shell (`call` events).

### The OpenVPN import: the service `org.kachel.Nmcli`

`kachel/network` imports an OpenVPN file by the method `ImportOpenVpn` of the service `org.kachel.Nmcli`, on the system bus, with one
string: the absolute path. The real bus answers that call itself: it starts nmcli (`LC_ALL=C`, no shell, no stdin, stopped after 9 s),
and it does so only in `kachel run` on the desktop: not headless, without a fake, and never in `kachel render` or `kachel test`, also not with `--real dbus`. A fake bus and a run without a bus never start a program; they answer from their file
like any other service, and `tests/golden/run/network_openvpn` and `crates/kachel-cli/tests/network_vpn.rs` show it:
`"org.kachel.Nmcli": {"bus": "system", "objects": {"/": {"org.kachel.Nmcli": {"methods": {"ImportOpenVpn": {"answer":
[{"Str": "UUID"}]}}}}}}` answers the UUID of the new connection. The errors `org.kachel.Nmcli.NoPlugin`, `org.kachel.Nmcli.NoProgram` and
`org.kachel.Nmcli.Failed` (with the message) are the ones of the real answer.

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
