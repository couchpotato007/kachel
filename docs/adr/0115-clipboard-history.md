# 0115: `kachel/clipboard`, a history in memory

Date: 2026-12-27 · Status: accepted (decided by the user in the M14 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Decision
1. **Text and pictures** are recorded, in memory only: the history ends with the shell.
2. **Only a program that uses `kachel/clipboard` records.** Without it nothing is read.
3. **What a password manager marks as secret is never recorded.**
4. **Choosing an entry puts it on the clipboard.** The user pastes it. No key press is simulated.
5. **Limits, which a program can change:** 100 entries, 32 MB in total, 8 MB for one entry. The oldest go first; a text or picture that is already there moves
   to the top. Entries can be deleted one by one and all together.
6. **The primary selection is not recorded.**
7. **On a real display the inspector shows an agent only the number, kind and size of the entries**, never their content. Headless it shows everything.

## Details (proposed by Claude, for review)
- The protocol is `ext-data-control-v1`, else `wlr-data-control-unstable-v1`; niri 26.04 has both. A compositor with neither gives a warning and an empty
  history.
- Secret is an offer with the type `x-kde-passwordManagerHint`. It is decided from the offered types, before any content is read.
- An offer with text is recorded as text, also when it has a picture; else PNG, JPEG or WebP. A picture is kept in the bytes it came in, and a small preview
  is made on a worker.
- An offer larger than the limit is stopped while it is read. An owner that does not send within 2 s is given up.
- The history outlives a hot reload, and what the shell itself puts on the clipboard is not recorded twice.
- The rule of point 7 also covers `tree`, `state.get`, `find`, `record`, the logs and screenshots by the inspector while entries are shown. How this is done for
  content that a program copies into its own state is settled in the ticket and recorded here; what cannot be covered is named in the guide.
- This is the last feature of M14, and the first one to leave it if the milestone grows too large.

## Alternatives
- **A file on disk:** survives a restart, but leaves private text there.
