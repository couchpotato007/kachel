# The sandbox of `prompt`

`prompt/` is written from the outside (ADR 0123): with the packaged `kachel` and what it documents, nothing else. `scripts/prompt-sandbox.py`
makes a place where that holds. It needs Nix and bubblewrap, and is run from the root of a checkout or a worktree.

    scripts/prompt-sandbox.py new m18-360                        # a copy of the committed prompt/, and the packaged kachel
    scripts/prompt-sandbox.py exec m18-360 -- kachel check .     # a command in it
    scripts/prompt-sandbox.py take m18-360                       # the result into prompt/ of this checkout
    scripts/prompt-sandbox.py test                               # shows what can be reached and what cannot

## What is in it
- `/work/prompt`, writable: the folder of the shell. `/home/maker`, writable: an empty home that lasts as long as the sandbox.
- `kachel` as the flake packages it, with a software GPU driver, so that headless runs, film strips and the MCP server work.
- bash, coreutils, grep, sed, awk, find, diff, jq, python3, ripgrep.

Of the Nix store only the closures of these packages are there. The repository, the real home, the Nix daemon, git, gh, tokens, the sockets
of the session and the network are not. `test` shows each of these points.

A headless run with a fake clock ends when nothing is left to do; with `--inspect-socket PATH` it stays and can be asked.

## The way back
1. `take` in a worktree whose branch starts at the commit that `new` named. It replaces `prompt/` and commits nothing. It refuses a `prompt/`
   with changes that are not committed, and symbolic links, which could name a file outside.
2. The main session reads the diff and the findings, runs Kachel's suite, commits, and merges as with any branch.

## A newer `kachel`
After the fix of a blocker is merged: `scripts/prompt-sandbox.py update NAME` from a checkout that has it. It builds the package again and
changes the link; the files of the shell stay. The next `exec` uses it.

The work order is made from the template in `prompt-work-order.md`.
