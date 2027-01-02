# 0123: The validation shell `prompt`

Date: 2026-12-31 · Status: accepted (decided by the user in the M16 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
SPEC section 14 planned a large shell in Kachel, to check whether the language and its services suffice. It is now decided: a shell with the
scope of Noctalia and DankMaterialShell, for the user's daily use.

## Decision
1. **It is called `prompt` and lives in this repository**, in the folder `prompt/`, and is a package of the flake.
2. **It is built from the outside.** Whoever writes it has only what a user of the binary has: `kachel doc` with its guides, `explain`, `check`,
   `inspect`, `record`, the language server and the MCP server. `crates/`, `docs/adr/` and `examples/` are out of bounds. A guide that sends the
   reader to `examples/bar` is a finding.
3. **Findings are recorded, not worked in silently:** what was wanted, how it had to be written, how it should read, how much it hurts. While
   the shell is built, Kachel changes only for blockers and bugs, each in a ticket of its own with a test. The rest is collected, and the user
   decides on it at the end.
4. **The look is a modern terminal:** monospaced, thin lines, titles in the frame, prompt and cursor as motifs, with soft motion, glow and shaders.
   A CRT effect can be switched on.
5. **Panels grow out of the bar.** With the setting "attached" (the default) a panel has no gap to the bar and the line of the bar opens into its
   frame; with "floating" it has a gap and a frame of its own. The launcher, dialogs and toasts always float.
6. **Budgets on the user's laptop:** at rest at most 0.2 % CPU and 100 MB, 10 % CPU while a panel moves. Decoration stops when it is not seen and on
   battery. The numbers are estimates and are reviewed after the first measurement.
7. **It comes in M18**, after the services (M16, M17). Drafts of the look are made before.

## Amended in the M18 session (2027-01-02, decided by the user)
1. **The drafts of the look are the first ticket**, and the user's choice is the second; all parts of the shell are blocked by it, the sandbox is not. The main session writes
   the drafts from the documentation alone. Their code is thrown away.
2. **Two stages.** After the first the user changes over to the shell, and the budgets are measured and set anew. Issue #335 lists the parts of each.
3. **A blocker** is a user story that cannot be met even with a detour, or a budget that Kachel itself breaks. Everything else but a bug is a finding.
4. **The outside is a rule of the work order, not a wall** (changed by the user on the same day, after a narrow sandbox was built and tried in #359 and
   #360: not worth its effort). The agents are ordinary Haiku agents of the main session in the repository. The order tells them what is out of
   bounds, and the main session looks through their commands afterwards. The main session gives no hints from the sources; a hint that is needed is a finding.
5. **Nix gives defaults, the shell's own file wins.** A Home Manager module starts the shell as a service; "reset" goes back to the default of Nix. The
   shell can read its 16 colors from a file, so that a theme managed by Nix holds here too.
6. **Color files:** always for niri; for GTK, the terminals and `gsettings` a switch each, off by default.
7. **No change of Kachel for screenshots and the overview:** screenshots go through `niri msg action`, and the overview shows icon and title, no live
   pictures.

## The look (#358, 2027-01-02, decided by the user)
The user chose the draft `soft` (`drafts/look/soft.kl`, film strips in `drafts/look/strips/soft/`), as it is. A mix, `lazy` with the round shapes of
`soft`, was built and seen; `soft` was still better. Nothing is taken from the other drafts; `glow` was too much cyberpunk. What that means:
- **Frames:** one line of about 1 px around the bar's panel, the launcher and the toast, with the title in the frame, and a soft shadow.
- **Corners:** 16 px at frames; the joints of panel and bar are curved by a smooth minimum (up to 30 px). Cursors, modules and today's cell are pills.
- **Colors:** warm and dark: ground `#221f26`, raised `#332e39`, line `#7d6f7c`, text `#ece3dc`, dim `#9a8d97`, one accent `#f2b394`. They are the
  defaults; the color file still replaces them.
- **Font:** Cascadia Mono, 13 px. The bar is 36 px high.
- **Motion:** springs with a small bounce (0.2 to 0.35, for small marks up to 0.5). The panel grows out of the bar like a drop (420 to 480 ms) and
  goes back without a bounce (220 ms). On a change of module one side leads (360 ms) and the other follows (560 ms). Texts rise and fade in, 35 ms apart.
- **Glow:** none. This narrows point 4 of the decision; shaders draw the shape and the shadow.
- **The seam:** the bar paints only its ground. One panel as wide as the output, always open right below it and click-through while closed, draws the
  line of the bar and the frame of the panel as one shape. Two surfaces that each draw a part tear while they move.

## Changed in the review of stage 1 (#382, 2027-01-02)
Decided by the user, who looked at the running shell:
- **The title stands in the frame line**, over it, on the ground of the panel. Before, it was cut at the top edge.
- **No line of keys** at the foot of a panel. `?` still shows the keys.
- **A sign of the bar stays visible while its panel is open.**
- **A panel at the edge of the screen merges with that edge:** no round corner and no line there. This holds for attached panels; a floating one
  keeps its gap and its frame.

Proposed by Claude, for review:
- The control center ends in a row "settings". The window was there before, but only by a call, the launcher or `m`.
- Toasts are hidden while the panel of the notifications is open, which shows the same texts.
- The lock screen is solid, whatever transparency the look has.
- The veil that dims a monitor whose light the shell cannot set is black, not the ground of the look, which turned a dark picture grey (finding
  of the user), and leaves 30 % of the light, as the dim of a backlight does. The power page says when a monitor only gets the veil.
- Icons are drawn for the largest scale of the connected outputs, because a component cannot ask for the scale of its own (finding 350).
- The budgets are measured with `prompt/measure.sh`. First numbers, on a desktop with software rendering: 0.0 % CPU and 88 MiB at rest, 9.8 % and
  96 MiB while a panel moves. The numbers of the laptop come in #383.

## Details (proposed by Claude, for review)
- The agents work in `prompt/`, in a worktree of their own when several work at once, with the packaged binary (`nix build .#kachel`), not with a
  build from the sources. An agent that read a source says so, and what it took from there is a finding.
- Findings are in `prompt/FINDINGS.md`, each with a number, a kind (bug, missing, awkward, gap in the documentation, tooling), a weight and the code
  as it is and as it should be. Blockers and bugs are also issues. The summary is `docs/validation-shell.md`.
- An agent that misunderstood the documentation is a finding too.

## Alternatives
- **A repository of its own:** the first plan; the user wants it here for now. The rule about sources then has to be kept by the work order.
- **Growing `examples/bar`:** its author knows the sources, so it would not show what the documentation lacks.
