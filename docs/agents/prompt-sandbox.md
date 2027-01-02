# The sandbox of `prompt`

`prompt/` is written from the outside (ADR 0123): with the packaged `kachel` and what it documents, nothing else. `scripts/prompt-sandbox.py`
makes a place where that holds. It needs Nix and bubblewrap, and is run from the root of a checkout or a worktree.

    scripts/prompt-sandbox.py new m18-360                        # a copy of the committed prompt/, and the packaged kachel
    scripts/prompt-sandbox.py exec m18-360 -- kachel check .     # a command in it
    scripts/prompt-sandbox.py run m18-360 ORDER.md               # a Haiku instance works on the order; its report goes to stdout
    scripts/prompt-sandbox.py take m18-360                       # the result into prompt/ of this checkout
    scripts/prompt-sandbox.py test                               # shows what can be reached and what cannot

## What is in it
- `/work/prompt`, writable: the folder of the shell. `/home/maker`, writable: an empty home that lasts as long as the sandbox.
- `kachel` as the flake packages it, with a software GPU driver, so that headless runs, film strips and the MCP server work.
- bash, coreutils, grep, sed, awk, find, diff, jq, python3, ripgrep.

Of the Nix store only the closures of these packages are there. The repository, the real home, the Nix daemon, git, gh, tokens, the sockets
of the session and the network are not. `test` shows each of these points.

`run` adds what the instance needs to work: the package of Claude Code, the network for its API, and the short-lived access token of the login
outside (never the refresh token, and no GitHub token). Its permission prompts are off, as nobody is there to answer them: the sandbox is
the limit. It has the file tools, Bash and the MCP server `kachel`, but no agents and no web tools. The network is not filtered, so that the
instance stays away from the web is a rule of the work order, not a wall. Pictures for it (film strips of a look) are copied into the
folder `home` of the sandbox before.

A headless run with a fake clock ends when nothing is left to do; with `--inspect-socket PATH` it stays and can be asked.

## The way back
1. `take` in a worktree whose branch starts at the commit that `new` named. It replaces `prompt/` and commits nothing. It refuses a `prompt/`
   with changes that are not committed, and symbolic links, which could name a file outside.
2. The main session reads the diff and the findings, runs Kachel's suite, commits, and merges as with any branch.

## A newer `kachel`
After the fix of a blocker is merged: `scripts/prompt-sandbox.py update NAME` from a checkout that has it. It builds the package again and
changes the link; the files of the shell stay. The next `exec` uses it.

The work order is made from the template in `prompt-work-order.md`.
