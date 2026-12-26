# 0104: `kachel/media`, players over MPRIS

Date: 2026-12-26 · Status: accepted (decided by the user in the M13 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
Players offer themselves on the session bus as `org.mpris.MediaPlayer2.*`. Several may run at once. Some, Spotify among them, name the cover
by a web address, and Kachel cannot load anything from the web.

## Decision
1. **All players are a list, and one is current:** the one that played last.
2. **Values and actions:** title, artist, album, position, cover; play and pause, next, previous, seek.
3. **Covers from the web are loaded by the service**, over `https` only, with a limit on the size and a cache. This stays inside
   `kachel/media`. A general `std/http` is a topic of its own.

## Details (proposed by Claude, for review)
- MPRIS does not report the position as it moves. The service computes it from the last known one, the rate and the time, and only while
  something reads it, so that a bar without a position display stays idle.
- An action that a player does not offer is marked as such, so that a program can leave its button out.
- Loading happens on the worker thread of the pictures (ADR 0079), with a time limit. A redirect must be `https` too. While it loads and
  when it fails there is no cover. The cache lies in the user's cache directory and has a limit.
- A headless run loads nothing from the web; the fake names a file for an address.
- What the `https` client adds to the binary is measured and recorded here.

## Alternatives
- Local covers only: no network in the runtime, but no cover for Spotify.
