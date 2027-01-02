# Requests over `https` and at home (`std/http`)

`std/http` sends a request and calls a callback with the answer (ADR 0125, #342, #343). It sends `GET`, `POST`, `PUT`, `PATCH`
and `DELETE`, with headers and a text or JSON body, to `https` addresses, and to `http` addresses at this machine and in the
home network (a device like a lamp or a plug). A program reads a JSON answer with `std/json`. This guide shows the request,
the answer, the methods and bodies, the problems, a device at home, a whole program that reads a temperature every 30 minutes,
and how a fake answers in a headless run.

## The request

```kachel check
import "std/http"

pub fn main()
  http.get("https://example.test/now?key=KEY", [{name = "X-Token", value = "TOKEN"}], http.limits(), fn(r) show(r) end)
end

fn show(r: Result[http.Response, http.Problem])
  match r
    Ok(res) => print("{res.status} {res.body}")
    Err(p) => print("problem: {p.text}")
  end
end
```

- `get(url, headers, limits, callback)` is an action: it is called in a handler, a `main`, or a component's body. It is not allowed
  in a binding or a `derived` value (E0510). The callback runs once, as a handler, with the answer or the problem.
- An address is `https` (any host), or `http` to an address of the home network (see "A device at home"). An address that is
  neither, or has a user or a password, is refused at once.
- A space and a letter outside ASCII in the path and the query are sent with their percent codes (`München` as `M%C3%BCnchen`), as
  a browser does it; codes that are there already stay. A text that the user typed may also hold signs with a meaning in an address:
  replace `%` by `%25` first, then `&` by `%26`, `+` by `%2B` and `#` by `%23`.
- A header is a record `{name, value}`. Its name and value must be valid HTTP text; an invalid one is `Invalid`.
- The answer is a `Response`: `status` (any status: a status outside 200 to 299 is still `Ok`, and the program decides what
  it means), `headers` (names in lower case), and `body` as text.
- `limits()` gives 10 seconds and 1 MiB. A limit is `{time = ..., size = ...}`; a larger one is cut to 60 seconds and 16 MiB.
  The time covers the whole request, the name lookup included.

## Methods and bodies

`send(method, url, headers, body, limits, callback)` is the same action for the other methods. `method` is one of `Post`, `Put`,
`Patch` and `Delete`; `body` is `NoBody`, `Text(text)` (sent as `text/plain; charset=utf-8`) or `Json(text)` (sent as
`application/json`). A JSON text is written with `json.encode`, as in `std/json`:

```kachel check
import "std/http"
import "std/json"

pub fn main()
  let item = {name = "lamp", on = true}
  http.send(http.Put, "https://example.test/items/1", [], http.Json(json.encode(item)), http.limits(), fn(r) show(r) end)
  http.send(http.Delete, "https://example.test/items/1", [], http.NoBody, http.limits(), fn(r) show(r) end)
end

fn show(r: Result[http.Response, http.Problem])
  match r
    Ok(res) => print("{res.status} {res.body}")
    Err(p) => print("problem: {p.text}")
  end
end
```

- A program's own `Content-Type` header is kept; any letter case of its name counts.
- One call is at most one request on the wire. Nothing is repeated by itself, and only a `GET` follows redirects (at most three,
  and never from `https` to `http`). A `POST` that is answered with a redirect gives that answer with its status.
- A problem after the request was sent (`TimedOut`, `NoConnection`, or the owner of the request ended) does not say whether the
  server acted on it. The program decides whether to ask again; a switch that may be asked twice needs a flag of its own.

## A device at home

A light of Home Assistant, or a plug of a Shelly, is reached over plain `http` at its address in the home network. `http` reaches
an address only when it is this machine (`127.0.0.0/8`, `::1`), a private IPv4 range (`10/8`, `172.16/12`, `192.168/16`),
link-local (`169.254/16`, `fe80::/10`), or a unique local IPv6 address (`fc00::/7`), and an IPv4 address written as IPv6
(`::ffff:192.168.1.20`) is its IPv4 address. A name is looked up once for each request and each redirect; `http` keeps only its
addresses at home, and the connection is made to those. A name with no address at home is refused before a socket is opened,
also when the name points to the internet at the second lookup. A literal address is checked as it is written.

The program below switches a light and shows its state. The token is a file of its own (`~/.config/kachel/home-assistant.token`,
the text of the token alone): the program reads it for each request and never prints it, and a header value is in no log and no
problem text. A missing file is shown as "no token file", and no request is sent. A press switches the light, and the state is
read again after the switch. A press while the switch is not answered does nothing.

```kachel check
import "kachel/shell"
import "std/fs"
import "std/http"
import "std/json"
import "std/str"

let base = "http://homeassistant.local:8123"
let token_file = "~/.config/kachel/home-assistant.token"

-- The state of the light as the house last said it: "on" or "off", "" before the first answer.
state light: string = ""
-- What the lamp shows instead of the state when something went wrong; "" when nothing did.
state note: string = ""
-- Whether a switch is on its way: a press meanwhile does nothing.
state busy: bool = false

fn auth(token: string): [http.Header]
  [{name = "Authorization", value = "Bearer {token}"}]
end

-- Reads the state of the light again: at the start, and after each switch.
fn read_light()
  match fs.read(token_file)
    Err(_) => problem("no token file")
    Ok(token) => http.get("{base}/api/states/light.desk", auth(token), http.limits(), fn(r) light_read(r) end)
  end
end

fn light_read(r: Result[http.Response, http.Problem])
  match r
    Ok(res) => learn(res.status, res.body)
    Err(p) => problem(p.text)
  end
end

-- The answer of Home Assistant holds the state as `"state":"on"` (compact JSON). A key of a record cannot be `state`, so the
-- program looks for the text of each state instead of decoding the answer.
fn learn(status: int, body: string)
  if status != 200 then
    problem("status {status}")
  elseif has(body, "\"state\":\"on\"") then
    show_light("on")
  elseif has(body, "\"state\":\"off\"") then
    show_light("off")
  else
    problem("not a light")
  end
end

fn has(body: string, text: string): bool
  match str.find(body, text)
    Some(_) => true
    None => false
  end
end

fn show_light(value: string)
  light = value
  note = ""
end

fn problem(text: string)
  note = text
end

-- A press switches the light, unless a switch is on its way.
fn press()
  if busy then
    ()
  else
    match fs.read(token_file)
      Err(_) => problem("no token file")
      Ok(token) => switch(token)
    end
  end
end

fn switch(token: string)
  busy = true
  http.send(http.Post, "{base}/api/services/light/toggle", auth(token), http.Json(json.encode({entity_id = "light.desk"})), http.limits(), fn(r) switched(r) end)
end

fn switched(r: Result[http.Response, http.Problem])
  busy = false
  match r
    Ok(_) => read_light()
    Err(p) => problem(p.text)
  end
end

fn label(): string
  if note != "" then note
  elseif light == "on" then "On"
  elseif light == "off" then "Off"
  else "..."
  end
end

component Lamp()
  Box {
    id = "lamp", width = 160px, height = 40px, padding = 8px, paint = [Fill(#334155ff)],
    on_click = fn() press() end,
    Text { id = "lamp_label", text = label() },
  }
end

pub fn main()
  read_light()
  shell.bar({output = "DP-1", anchor = Top, height = 40px}, Lamp {})
end
```

Home Assistant writes the state compact, as `"state":"on"`; the program looks for that text, because a record cannot have a field
named `state` (a keyword). A lamp that answers with other spacing shows "not a light". The program is the golden case
`inspect/http_home`, which runs the same program on a fake (with the output name of a headless run): the token is in the fake file
system (`disk/`), the light answers from the fake, and the fake's `address` stands for the name of the light at home.

## A whole program: the temperature every 30 minutes

This program shows the temperature of one fixed place (Berlin, from Open-Meteo) in a small bar. It asks when it starts and 30
minutes after each answer or problem, one request at a time. The last answer stays in the state at the top, with the time it came.
The text is "4.5 °C" while that answer is younger than 30 minutes, "4.5 °C, 40 min old" when it is older, and "-" before the
first answer. A problem changes neither the value nor its time.

```kachel check
import "kachel/shell"
import "std/http"
import "std/json"
import "std/option"
import "std/time"

let url = "https://api.open-meteo.com/v1/forecast?latitude=52.52&longitude=13.41&current=temperature_2m"

type Current = {current: {temperature_2m: float}}
type Reading = {temp: float, at: Time}

-- The last answer: its temperature and the time it came.
state last: Option[Reading] = None

fn minutes(from: Time, to: Time): int
  int(float(time.between(from, to)) / 60000.0)
end

fn label(value: Option[Reading], now: Time): string
  match value
    None => "-"
    Some(r) => shown(r, minutes(r.at, now))
  end
end

fn shown(r: Reading, age: int): string
  if age < 30 then "{r.temp} °C" else "{r.temp} °C, {age} min old" end
end

fn ask()
  http.get(url, [], http.limits(), fn(r) answered(r) end)
end

fn answered(r: Result[http.Response, http.Problem])
  match r
    Ok(res) => take(res.body)
    Err(_) => ()
  end
  time.after(1800s, fn() ask() end)
end

fn take(body: string)
  let read: Result[Current, string] = json.decode(body)
  match read
    Ok(now) => remember(now.current.temperature_2m)
    Err(_) => ()
  end
end

fn remember(temp: float)
  last = Some({temp = temp, at = time.current()})
end

component Weather()
  derived now = time.now(60s)
  Text { id = "weather", text = label(last, now), size = 12px }
end

pub fn main()
  ask()
  shell.bar({output = "DP-1", anchor = Top, height = 30px}, Weather {})
end
```

`json.decode` takes its type from the annotation of the `let`, as in `std/json`. The state is a file's state: the bar keeps it while
the program runs. `http.get` is an action, so `ask` and `answered` are called from `main` and from handlers, never from a binding.

## Problems

A request that has no answer gives a `Problem` with its `kind` and a `text` that is fit to show:

- `Invalid`: the address or a header is not valid.
- `NotAllowed`: an address that is neither `https` nor `http`, `http` to an address outside the home network, or a redirect that
  is not followed (a fourth redirect, or one from `https` to `http`). Its text names the rule: "plain http reaches only this
  machine and the home network", "a redirect from https to http", "too many redirects".
- `NoConnection`: the name or the connection failed, or the run has no connection (a headless run without a fake).
- `NotTrusted`: the certificate is not trusted. There is no way to switch that off.
- `TimedOut`: the request took longer than its time limit.
- `TooLarge`: the body is larger than its size limit.
- `NotText`: the body is not UTF-8.

The text never holds a header value or a query. A header value is a token often, and a query may hold a key: neither is in a log,
a problem, or the inspector. The address is shown without its user part (a password), its query and its fragment. A token in the
path, as in a Telegram address (`https://api.telegram.org/bot<token>/getMe`), is shown: the address must stay recognisable, so a
secret belongs into a header.

## Who owns a request

A request belongs to the scope that asked for it:

- A request made in a component's body ends with that element or branch: when it is gone, no callback runs, and the connection is
  given up at the next step or read.
- A request made in a handler or a callback ends with the program's generation: a hot reload, or the end of the run, ends it in the
  same way.

A program that only waits for an answer stays alive until the callback has run.

## Limits on the pool

At most four requests run at once, and at most two for one host (name and port); the rest waits in the order it was asked.
No thread waits without a request. The loop never waits for a request.

## A fake in a headless run

`--fake http=FILE` answers from a JSON file. An address without an answer has no connection. Each answer has its `method` (`GET`,
`POST`, `PUT`, `PATCH` or `DELETE`), its `url` (the whole address with its query), its `status`, its `headers`, and a `body` or a
`file` (a path relative to the fake file), and `after_ms` (the time it takes, at most the limit of the request). Two optional
fields narrow it: `sent` (the answer comes only for a request whose body is exactly that text), and `address` (the address the
name has: an `http` request is checked against it with the rule of the home network; a name without one counts as at home):

```json
{"answers": [
  {"method": "GET", "url": "https://example.test/now?key=KEY", "status": 200,
   "headers": {"Content-Type": "application/json"}, "body": "{\"temp\": 4.5}", "after_ms": 100},
  {"method": "GET", "url": "https://slow.test/x", "status": 200, "body": "late", "after_ms": 20000},
  {"method": "GET", "url": "https://down.test/x", "problem": "NoConnection"}
]}
```

Several answers with the same method, address and body are given in turn: the first request gets the first of them, the second
request the second, and the last one repeats. So an address can answer once and then have no connection. The turns go on over a
hot reload.

A problem answer names its kind (`Invalid`, `NotAllowed`, `NoConnection`, `NotTrusted`, `TimedOut`, `TooLarge`, `NotText`). An answer
after the limit of time is `TimedOut` at that limit. The fake logs each request as `METHOD https://host/path?... headers: NAME ...`,
with the names of the headers and never their values, and with `sent: BYTES` for a request with a body, never the body itself;
`--fake-log FILE` writes that log to the file.

A run that is not headless and has no fake asks the network. A headless run never does.

## What is not checked with the real thing

The tests talk to a server on this machine and to the fake, never to the internet or the home network. Not checked with the real thing: a
service on the internet, a real Home Assistant, a real plug, and a name such as `homeassistant.local` in a real home network.
