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

## Details (proposed by Claude, for review)
- The agents work in a directory outside the repository that holds the shell and the binary alone. The main session copies the result into `prompt/`.
- Findings are in `prompt/FINDINGS.md`, each with a number, a kind (bug, missing, awkward, gap in the documentation, tooling), a weight and the code
  as it is and as it should be. Blockers and bugs are also issues. The summary is `docs/validation-shell.md`.
- An agent that misunderstood the documentation is a finding too.

## Alternatives
- **A repository of its own:** the first plan; the user wants it here for now. The rule about sources then has to be kept by the working directory.
- **Growing `examples/bar`:** its author knows the sources, so it would not show what the documentation lacks.
