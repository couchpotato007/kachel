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

## Letters outside ASCII (#388)
- **Decided** (Claude, for review): a space and each letter outside ASCII after the host is written with its percent codes before the
  address is checked (`kachel_http::encoded`), as a browser does it. Before, `?name=München` was `Invalid`, and a program had no way to
  write the codes, since `std/str` gives no bytes. `&`, `+`, `#` and `%` stay as they are: only the program knows what they mean. The host
  is left alone: no international names (they need Punycode), they are `Invalid`. The fake compares addresses in this form, so its file may use either.

## Built (#343)
- **Decided** (Claude, for review): `send(method, url, headers, body, limits, callback)` with `Method` (`Post`, `Put`, `Patch`, `Delete`)
  and `Body` (`NoBody`, `Text`, `Json`). `get` keeps its API and behaviour. One raw function, `send_raw`, serves both; its method
  codes are 0 for `GET` and 1 to 4 for the others, its body kinds 0, 1 (text) and 2 (JSON). `Content-Type` is
  `text/plain; charset=utf-8` or `application/json` unless the program gave one (any letter case).
- **Decided**: one call is one request, with a new agent per hop, so no connection is reused and nothing is repeated. Only a `GET`
  follows redirects; any other method gets its 3xx answer as `Ok`.
- **Decided**: the home network is `kachel_http::home_network(ip)`, with the edges of each range tested on both sides. An address
  that is literal is checked in `check`, before anything is sent. A name is looked up once per hop by `Resolve`, which keeps only
  the home addresses for `http`, and the client connects to exactly those. A name with none is `NotAllowed` and no socket is
  opened. The lookup is a function in `Config` (`None` is the system resolver, with the time limit), so the tests give their own
  answers; the resolved address, not the name, decides, also after a redirect.
- **Decided**: a refusal names its rule in its text: "plain http reaches only this machine and the home network", "only https and
  http are allowed", "a redirect from https to http", "too many redirects". The other kinds keep their texts. Headers go only to the
  same scheme, host and port as the first address; `host_and_port` takes 80 for `http` and 443 for `https`.
- **Decided**: the body is treated as a header: no log, no problem text, no inspector answer has its text. The log and the inspector
  show `sent: BYTES`. The inspector shows the real method.
- **Decided**: the fake takes all five methods; an optional `sent` makes an answer match only that body, and an optional `address`
  is checked against `home_network` for an `http` request. The turns are kept per method, address and body.
- **Decided**: the `Content-Type` that the program did not give is one of the header names in the log and the inspector, since the
  client sends it.
- **Open** (for review): no limit is set on the size of a request body; the limits of #342 cover the answers only.
- **Decided**: the guide says that a sent request may have had its effect when it ends as `TimedOut` or `NoConnection`, or when its owner
  ended, and that the program decides whether to ask again. A request still waiting in the pool is not sent when its owner ends.
- **Demo**: `examples/bar/lamp.kl`, a tile "Lamp" in the control center for a Shelly plug (`Switch.GetStatus`, `Switch.Toggle`), shown
  when the setting `lamp` (in the settings file only, default empty) is not empty. It asks when the control center opens; On, Off or
  No connection; a press while a request runs, or before the state is known, does nothing.
- **Tests**: `crates/kachel-http` (the home network table, the check of the addresses, `host_and_port`, and in `tests/client.rs` the
  methods and bodies on a plain server, no retry, no redirect for a POST, the DNS cases with a replaced lookup, and the redirects over
  the schemes); `crates/kachel-ir/src/http/fake.rs` (bodies, turns per method, the address check, the file's checks);
  `crates/kachel-cli/tests/http_secrets.rs` (bodies, a token header and an `http` address); golden `run/http_send` (the five methods and
  their bodies, the refusals, with the fake), `inspect/http_home` (the guide's program on a fake file system), `inspect/bar_lamp` and
  `inspect/bar_lamp_off`.
- **Decided**: a fake `http` name without an `address` counts as at home, so `run/http` gives its `http://plain.test/x` a public one to
  show the refusal.
- **Amended by the review (#356), proposed**: the user part of an address ends at the last `@` of the whole rest of the address, so a
  password with `/`, `?` or `#` is hidden too; an `@` in the path counts the same way, so the host is hidden then as well (rather too
  much than too little). A token in the path is not hidden: the address must stay recognisable, and a secret belongs into a header.
  `Request` and `Response` have a hand-written `Debug` (the address as `shown`, the header names, the body's size; no value, no text).
  A method code that is none of the five is refused (`Invalid`), not sent as a `GET`. The limits are cut to the most in `request`.
  The warning W0024 of a cover shows its address as `shown`.
- **Found**: a record field cannot be named `state` (a keyword), so Home Assistant's `state` is read by its text, not by `json.decode`.
