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
