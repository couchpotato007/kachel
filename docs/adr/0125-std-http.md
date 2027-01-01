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
