# Three drafts of the look (#357)

The user chose `soft` (#358, ADR 0123 "The look"). The code of the drafts is thrown away, the shell is written anew. Run one on niri, from the root of the repository; Ctrl+C ends it:

    nix run .#kachel -- run drafts/look/lazy.kl
    nix run .#kachel -- run drafts/look/glow.kl
    nix run .#kachel -- run drafts/look/soft.kl
    nix run .#kachel -- run drafts/look/mix.kl

`mix` came after the user's first look at the three (#358): the terminal of `lazy` with the round joints, corners and cursors of `soft`.

| | `lazy` | `glow` | `soft` |
|---|---|---|---|
| Idea | a quiet terminal program, as lazygit | a dark tube | a warm, round drop |
| Frame | square, 1 px, one accent | cut corners, halo, scanlines | round corners, curved joints with the bar |
| Panel opens | the line draws itself around it | switches on: widens, then opens downwards | grows out of the bar and settles |
| Change of module | short glide, 160 ms | spring without a bounce, a light runs along the frame | one side leads, the other follows |
| Text | types itself | decodes | rises and fades in |
| Cursor | inverted line | luminous line with an edge | pill |
| Font | JetBrains Mono | IBM Plex Mono | Cascadia Mono |

- Click a module at the right of the bar for its panel, another one for the change, the same one or the empty desktop to close.
  Keys in a panel: `1` `2` `3` or Tab change, `j`/`k` or arrows move, `h`/`l` change the volume, Escape closes.
- Click the prompt at the left for the launcher, or run `kachel call launcher toggle`. It lists and starts the installed programs.
- Click the small sign left of the modules for a toast, or run `kachel call toast show`.
- Workspaces, window title, clock, calendar and programs are real. Network, volume and the toast are samples and change nothing.
- `strips/` has the film strips. `nix develop -c drafts/look/strips.sh lazy` makes them again.

What was missing or awkward is in [FINDINGS.md](FINDINGS.md).
