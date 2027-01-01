# Claude Code in a sandbox

`nix run .#jailed-claude-code` starts Claude Code in a bubblewrap sandbox
([jailed-agents](https://github.com/andersonjoseph/jailed-agents), pinned in `flake.lock`). Linux with a Nix daemon.

## Start

From the root of the checkout, not from a worktree, so that `.git` and `.worktrees/` are both inside:

    GH_TOKEN=$(gh auth token) nix run .#jailed-claude-code

Arguments for Claude Code go after `--`. Without `GH_TOKEN` everything works except `gh`, `git fetch` and `git push`.
The toolchain comes from the devshell as usual: `nix develop -c cargo test`.

## What it sees

- The folder it is started in, writable.
- `~/.claude` and `~/.claude.json`, writable: login, settings, memory. They are created when they are missing.
- `~/.gitconfig` and `~/.config/git`, read only.
- A home of its own, kept in `~/.local/share/jail.nix/home/kachel` of the real home: cargo's and Kachel's caches. It may be
  deleted at any time; the next build is then a full one.
- The network, and the Nix daemon: it can build and run any package.

Everything else of the home is not there: no SSH keys, no browser, no other project. Git reaches GitHub over HTTPS with the token;
the remote `git@github.com:...` is rewritten inside the sandbox only.

## Limits

- No Wayland socket, D-Bus, PipeWire or GPU of the session. The tests need none of them (nested niri, private buses, lavapipe).
  `kachel run` on the real desktop is started outside.
- The token has all the rights that it has outside. A fine-grained token for this repository alone is safer.
- A program in the sandbox can change `~/.claude`, which Claude Code outside reads too.
