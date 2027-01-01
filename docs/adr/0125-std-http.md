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

## Built (#342, part 1)
- **Decided** (Claude, for review): the client is the crate `crates/kachel-http` (`get(url, headers, Limits, &Config) -> Result<Response, Failure>`,
  blocking). It is on `ureq` 3 with rustls and ring, as `kachel-cover` was. `Response.body` is bytes: a text is checked by the caller.
  `Failure`: `Invalid`, `NotAllowed`, `NoConnection`, `NotTrusted`, `TimedOut`, `TooLarge`. Limits are cut to 60 s and 16 MiB (`Limits::clamped`).
- **Decided**: at most 3 redirects, each `https`; a fourth, or one to `http`, is `NotAllowed`. The headers of the program go only to the host
  and port of the first address. A status outside 200 to 299 is an answer. The failure texts hold no header value and no query (`shown`).
- **Decided**: the name is resolved through the resolver `Resolve` of the client, once per hop; #343 filters the addresses there.
- **Covers**: `kachel-cover::load` keeps its API and its 18 tests; its fetch is `kachel_http::get`. Its `Config::max_redirects` is gone (fixed at 3).
- **Tests**: `crates/kachel-http/tests/client.rs` (14, a local TLS server with `127.0.0.1` and `localhost` in its certificate).
- **Not yet**: `std/http` (the package and its intrinsic), the worker pool (4 at once, 2 per host) and the request's end with its owner,
  `--fake http=FILE`, the golden cases, `docs/guides/http.md`, the bar demo and the weather.

## Built (#342, part 2)
- **Decided** (Claude, for review): `std/http` is the package `crates/kachel-std/std/http/http.kl` (`get`, `limits`, the types). The native
  `get_raw` is an action (`HttpOp::Get`, `services::http_op`): it registers the request with its owner (`state().owner`) and its callback, and
  `Sched::http_get` answers it, by the fake after `after_ms`, by a thread of the pool, or at once (refused, or no connection in a headless run).
  The callback is `fn(int, int, [string], [string], string, string)`; the Kachel side builds the `Result`. Code 0 is an answer, 1 to 7 the
  `Kind` in order.
- **Decided**: the pool (`crates/kachel-ir/src/http/pool.rs`): at most 4 requests at once and at most 2 per host (name and port); a thread
  lives while a request may run. Answers come back through a channel to the loop (`Action::HttpAnswer`).
- **Decided**: owners. `release_owner` of a component or a branch ends its requests: the callback is dropped and the cancel flag is set
  (`kachel_http::get_until` looks at it before each request of a redirect and at each read). A request of a handler or a callback has
  `ROOT_OWNER`, and ends with the generation (`take_fakes`). A request with no answer counts as open work (`open_procs`).
- **Decided**: a run that is not headless and has no fake asks the network (`ServiceFakes::real_http`); a headless run has no connection.
- **Fake**: `--fake http=FILE` and `--fake-log FILE` (`crates/kachel-ir/src/http/fake.rs`). Only `GET` is answered so far. A fake answer over
  the time limit is `TimedOut` at the limit; a body over the size limit is `TooLarge`.
- **Tests**: `crates/kachel-ir/src/http/pool.rs` (2: the limits of 4 and 2 in order, a cancelled request never runs); the secrets unit test in
  `crates/kachel-ir/src/http/fake.rs` (the log and the answers hold neither a query nor a header value); the golden case `run/http` (the fake,
  the refusal, the no-connection, the timeout); the client tests of `crates/kachel-http/tests/client.rs` (14) and `kachel-cover` (18).
- **Not yet**: the inspector does not list requests (so no inspector secret test); the owner tests on the Kachel level (a component's body and
  a branch, on both backends) are not written, only the release in `Service::release_where`; the weather guide program and the bar demo.
