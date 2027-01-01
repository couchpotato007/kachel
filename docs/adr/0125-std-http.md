# 0125: `std/http`

Date: 2027-01-01 · Status: accepted (decided by the user in the M17 grilling session). The points under "Details" are proposed (decided by
Claude, for review). Takes up the general client that ADR 0104, point 3, left open.

## Decision
1. **Requests:** `GET`, `POST`, `PUT`, `PATCH` and `DELETE`, with headers, and a text or JSON as the body. One request has one answer.
2. **`https` everywhere; `http` only to this machine and the home network.** Devices at home often have no certificate. A plain request to the
   internet is refused with a clear message.
3. **The address that is connected to decides,** not the name, and it is checked again after a redirect.
4. **The values of headers are in no log and no answer of the inspector,** since they often hold a token.
5. **Not in it:** streaming, WebSockets, cookies, large downloads, a server.

## Details (proposed by Claude, for review)
- The home network is loopback, the private IPv4 ranges, link-local, and the unique local IPv6 addresses.
- Only a `GET` follows redirects, at most 3. None leads from `https` to `http`. Headers of the program are not sent on to another host.
- The name is resolved once and that address is used, so that a second answer of the DNS cannot get around point 3.
- Every request has a limit of time and of size. Nothing is repeated by itself.
- A status outside 200 to 299 is an answer with its status, not a failure: the program decides.
- The query of an address is hidden like a header, since some services take their key there.
- Certificates are checked against the same roots as the covers (ADR 0104). One that is not trusted is refused, with no way to switch that off.
- Kachel keeps no token. A program reads its own from a file.
- A headless run reaches nothing; a fake answers from a file.

## Alternatives
- **`GET` over `https` only:** enough for the weather, but no device at home could be controlled.
- **`http` everywhere:** a token or an answer could be read or changed on the way, without the user seeing it.

## Built (#342)
- **Decided** (Claude, for review): the client is the crate `crates/kachel-http` (`get`, blocking, on `ureq` 3 with rustls and ring, as
  `kachel-cover` was). `Response.body` is bytes: a text is checked by the caller. `Failure`: `Invalid`, `NotAllowed`, `NoConnection`,
  `NotTrusted`, `TimedOut`, `TooLarge`. Limits are cut to 60 s and 16 MiB (`Limits::clamped`). At most three redirects, each `https`.
  A status outside 200 to 299 is an answer.
- **Decided**: one check of an address and its headers (`kachel_http::check`) and one shown form of an address (`kachel_http::shown`): the
  user part, the query and the fragment are never shown, and a string without a scheme shows as "(not a web address)". The failure texts,
  the inspector and the fake log hold no header value, no query and no password.
- **Decided**: the name is resolved through the resolver `Resolve` of the client, once per hop. It is not yet pinned to the address that
  was checked (a known gap, for #343).
- **Decided** (`std/http` is `crates/kachel-std/std/http/http.kl`): `get_raw` is an action (`HttpOp::Get`, `services::http_op`). It registers
  the request with its owner and its callback; `Sched::http_get` answers it by the fake after `after_ms`, by a thread of the pool, or at once
  (refused, or no connection in a headless run). Code 0 is an answer, 1 to 7 the `Kind` in order.
- **Decided**: the pool (`crates/kachel-ir/src/http/pool.rs`): at most 4 requests at once and at most 2 per host (name and port), in the
  order they were asked. A thread lives while a request may run. A runner that panics gives its slot back and is answered as a connection
  problem. Answers come back through a channel to the loop (`Action::HttpAnswer`), and the callback runs in the handler that takes the
  request out of the table, so an owner that has ended gets no call.
- **Decided**: owners. The end of a component or a branch ends its requests (callback dropped, cancel flag set); a request of a handler or
  a callback ends with the generation: a hot reload ends every request of the old program. A request with no answer counts as open work:
  the loop waits for an answer of the pool (`Sched::busy`), and an answer of a fake is a pending timer.
- **Decided**: a run that is not headless and has no fake asks the network (`ServiceFakes::real_http`); a headless run has no connection.
- **Fake**: `--fake http=FILE` (unknown fields are E0513) and `--fake-log FILE`. Only `GET` is answered. An answer over the time limit is
  `TimedOut` at that limit; a body over the size limit is `TooLarge`; a body that is not UTF-8 is `NotText`.
- **Inspector**: `http.requests` lists the waiting and running requests, and the answered ones with their status or problem (the last 32).
- **Covers**: `kachel-cover::load` keeps its API and its 18 tests.
- **Tests**: `crates/kachel-http` (3 unit tests and `tests/client.rs`, 14); `crates/kachel-ir/src/http` (6: the pool's limits, a cancelled
  request, a panicking runner, the password and the secrets of the fake); `crates/kachel-cli/tests/http_secrets.rs` (a whole run: no secret in
  stdout, stderr or the fake log); golden `run/http` (every kind of problem, the limits), `run/http_fake_unknown`, `inspect/http_owner` (a
  hidden branch ends its request, a click's request is answered, a hot reload ends the requests of the old program), `inspect/http_binding`
  (E0510 in a binding); the guide `docs/guides/http.md` is checked by `doc_examples` (including the weather program).
- **Decided** (for the demo of #342): the fake answers several entries with one address in turn (the first request gets the first
  entry, the last one repeats); the turns are kept by the fake, so they go on over a hot reload. This is "answered once, then no connection".
- **Decided**: the demo is `examples/bar/weather.kl`: one Text under the calendar grid (`calendar.kl`), `id = weather`, shown only when the
  file's setting `weather` is true (`settings/settings.kl`, default false, in the file only, not in the preferences). The Weather component
  exists while the calendar is open: its body asks when there is no answer yet or the last one is 30 minutes old or older, and closing the
  calendar ends that request. The last value and its time are a file state, so they stay while the calendar is closed. The place is one
  constant (Berlin, one address, no query secret). The text is "Berlin -" before the first answer, "Berlin 4.5 °C", and with the age
  ", N min old" once the answer is 30 minutes old or older.
- **Decided** (the guide's program, `docs/guides/http.md`): a file state, asked at the start and 30 minutes after each answer or problem,
  one request at a time; a problem changes neither the value nor its time. It runs as the golden case `inspect/http_weather` on a fake clock.
- **Tests** of the demo: `inspect/bar_weather` (the text after the opening, one request, the close; 31 minutes later the calendar
  opens again as `panel-2`, the text shows the age, and the weather asks again: no connection, the value stays), `inspect/bar_weather_off`
  (the setting off: no `#weather` and no request), `inspect/http_weather` (the guide's program on a fake clock: the value, the age 30 and 40
  minutes, the problem changes nothing).
