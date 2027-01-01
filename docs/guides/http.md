# Requests over `https` (`std/http`)

`std/http` asks an address over `https` and calls a callback with the answer (ADR 0125, #342). A program reads a JSON answer
with `std/json`; this guide shows the request, the answer, the problems, a whole program that reads a temperature every 30
minutes, and how a fake answers it in a headless run. Only `GET` so far.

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
- Only `https` is allowed. An address that is `http`, or has a user or a password, is refused at once.
- A header is a record `{name, value}`. Its name and value must be valid HTTP text; an invalid one is `Invalid`.
- The answer is a `Response`: `status` (any status: a status outside 200 to 299 is still `Ok`, and the program decides what
  it means), `headers` (names in lower case), and `body` as text.
- `limits()` gives 10 seconds and 1 MiB. A limit is `{time = ..., size = ...}`; a larger one is cut to 60 seconds and 16 MiB.
  The time covers the whole request, the name lookup included.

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
- `NotAllowed`: not `https`, or a redirect that is not followed (at most three redirects, each one `https`).
- `NoConnection`: the name or the connection failed, or the run has no connection (a headless run without a fake).
- `NotTrusted`: the certificate is not trusted. There is no way to switch that off.
- `TimedOut`: the request took longer than its time limit.
- `TooLarge`: the body is larger than its size limit.
- `NotText`: the body is not UTF-8.

The text never holds a header value or a query. A header value is a token often, and a query may hold a key: neither is in a log,
a problem, or the inspector.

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

`--fake http=FILE` answers from a JSON file. An address without an answer has no connection. Each answer has its `method` (only
`GET` so far), its `url` (the whole address with its query), its `status`, its `headers`, and a `body` or a `file` (a path
relative to the fake file), and `after_ms` (the time it takes, at most the limit of the request):

```json
{"answers": [
  {"method": "GET", "url": "https://example.test/now?key=KEY", "status": 200,
   "headers": {"Content-Type": "application/json"}, "body": "{\"temp\": 4.5}", "after_ms": 100},
  {"method": "GET", "url": "https://slow.test/x", "status": 200, "body": "late", "after_ms": 20000},
  {"method": "GET", "url": "https://down.test/x", "problem": "NoConnection"}
]}
```

Several answers with the same address are given in turn: the first request gets the first of them, the second request the
second, and the last one repeats. So an address can answer once and then have no connection. The turns go on over a hot reload.

A problem answer names its kind (`Invalid`, `NotAllowed`, `NoConnection`, `NotTrusted`, `TimedOut`, `TooLarge`, `NotText`). An answer
after the limit of time is `TimedOut` at that limit. The fake logs each request as `GET https://host/path?... headers: NAME ...`, with
the names of the headers and never their values; `--fake-log FILE` writes that log to the file.

A run that is not headless and has no fake asks the network. A headless run never does.
