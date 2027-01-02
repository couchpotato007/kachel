#!/usr/bin/env python3
"""The narrow sandbox in which `prompt/` is built from the outside (ADR 0123, docs/agents/prompt-sandbox.md).

  prompt-sandbox.py new NAME             a sandbox with a copy of the committed prompt/, and the packaged kachel of this checkout
  prompt-sandbox.py exec NAME -- CMD...  a command in it: no network, no home, no repository, no Nix
  prompt-sandbox.py run NAME ORDER       a Haiku instance works on the order (Markdown) in it, with the network for its API; its report goes to stdout
  prompt-sandbox.py update NAME          takes the packaged kachel of this checkout as it is now (after a fix of a blocker)
  prompt-sandbox.py take NAME            makes prompt/ of this checkout equal to the sandbox's; commits nothing
  prompt-sandbox.py test                 shows what can be reached from a sandbox and what cannot

Run it from the root of a checkout or a worktree. The sandboxes are in ~/.cache/prompt-sandbox ($PROMPT_SANDBOX)."""
import argparse, json, os, shutil, subprocess, sys, tempfile, time
from pathlib import Path

ROOT = Path(os.environ.get("PROMPT_SANDBOX") or "~/.cache/prompt-sandbox").expanduser()


def out(*cmd, **kw):
    return subprocess.run(cmd, check=True, stdout=subprocess.PIPE, text=True, **kw).stdout.strip()


def checkout():
    return Path(out("git", "rev-parse", "--show-toplevel"))


def sandbox(name):
    box = ROOT / name
    if not (box / "kachel").exists():
        sys.exit(f"no sandbox {name} in {ROOT}: make it with `new {name}`")
    return box


def package(box):
    """Builds the packaged kachel and the tools; the links keep them from Nix's garbage collection."""
    repo = checkout()
    for link, attr in (("kachel", "kachel"), ("tools", "prompt-sandbox-tools")):
        out("nix", "build", f"{repo}#{attr}", "--out-link", str(box / link))


def inside(box, cmd, claude=None, token=None, **kw):
    """Runs a command in the sandbox. Only the closures of the two packages are bound, not the store."""
    kachel, tools = (os.path.realpath(box / link) for link in ("kachel", "tools"))
    args = [shutil.which("bwrap") or sys.exit("bwrap is not on the PATH"), "--unshare-all", "--die-with-parent", "--new-session", "--tmpfs", "/"]
    if claude:  # Claude needs its API
        args += ["--share-net", "--ro-bind", os.path.realpath("/etc/resolv.conf"), "/etc/resolv.conf"]
        args += ["--ro-bind", os.path.realpath("/etc/ssl/certs/ca-bundle.crt"), "/etc/ssl/certs/ca-bundle.crt"]
    for path in sorted(set(out("nix-store", "-qR", kachel, tools, *([claude] if claude else [])).splitlines())):
        args += ["--ro-bind", path, path]
    args += ["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--perms", "0700", "--dir", "/run/user",
             "--symlink", f"{tools}/bin/bash", "/bin/sh", "--symlink", f"{tools}/bin/bash", "/bin/bash", "--symlink", f"{tools}/bin/env", "/usr/bin/env",
             "--bind", str(box / "home"), "/home/maker", "--bind", str(box / "prompt"), "/work/prompt", "--chdir", "/work/prompt"]
    icd = next(Path(tools, "share/vulkan/icd.d").glob("lvp_icd.*.json"))
    env = {"HOME": "/home/maker", "USER": "maker", "PATH": f"{kachel}/bin:{tools}/bin", "SHELL": "/bin/bash", "LANG": "C.UTF-8", "TERM": "dumb",
           "XDG_RUNTIME_DIR": "/run/user", "VK_ICD_FILENAMES": str(icd)}
    if token:
        env |= {"CLAUDE_CODE_OAUTH_TOKEN": token, "SSL_CERT_FILE": "/etc/ssl/certs/ca-bundle.crt"}
    return subprocess.run([*args, "--", *cmd], env=env, **kw)


def run(name, order):
    """Only the short-lived access token goes in, by the environment: with the refresh token an instance could end the login outside.
    The permission prompts are off inside, as nobody is there to answer them: the sandbox is the limit."""
    login = json.loads(Path("~/.claude/.credentials.json").expanduser().read_text())["claudeAiOauth"]
    if login["expiresAt"] / 1000 < time.time() + 600:
        sys.exit("the login of Claude Code ends within ten minutes: use it once outside, so that it is renewed")
    binary = os.environ.get("CLAUDE_CODE_EXECPATH") or shutil.which("claude") or sys.exit("Claude Code is not on the PATH")
    claude = str(Path(os.path.realpath(binary)).parent.parent)
    mcp = json.dumps({"mcpServers": {"kachel": {"command": "kachel", "args": ["mcp"]}}})
    cmd = [f"{claude}/bin/claude", "-p", "--model", "haiku", "--dangerously-skip-permissions", "--tools", "Bash,Edit,Read,Write,Glob,Grep",
           "--strict-mcp-config", "--mcp-config", mcp]
    sys.exit(inside(sandbox(name), cmd, claude=claude, token=login["accessToken"], input=Path(order).read_text(), text=True).returncode)


def new(name):
    box, repo = ROOT / name, checkout()
    if box.exists():
        sys.exit(f"{box} exists already")
    for d in ("home", "prompt"):
        (box / d).mkdir(parents=True)
    package(box)
    if out("git", "ls-tree", "HEAD", "prompt", cwd=repo):
        tar = subprocess.run(["git", "archive", "HEAD", "prompt"], cwd=repo, check=True, stdout=subprocess.PIPE).stdout
        subprocess.run(["tar", "-x", "-C", str(box)], input=tar, check=True)
    print(f"{box}\nbased on {out('git', 'log', '-1', '--format=%h %s', cwd=repo)}\n{os.path.realpath(box / 'kachel')}")


def take(name):
    box, repo = sandbox(name), checkout()
    if out("git", "status", "--porcelain", "--ignored", "--", "prompt", cwd=repo):
        sys.exit("prompt/ of this checkout has files or changes that are not committed")
    links = [p for p in (box / "prompt").rglob("*") if p.is_symlink()]
    if links:  # a link made inside could name a file of the real home
        sys.exit("symbolic links are not taken: " + ", ".join(map(str, links)))
    if not any((box / "prompt").iterdir()):
        sys.exit("the sandbox's prompt/ is empty")
    if (repo / "prompt").exists():
        shutil.rmtree(repo / "prompt")
    shutil.copytree(box / "prompt", repo / "prompt")
    print(out("git", "status", "--short", "--", "prompt", cwd=repo) or "no change")


# What it shows, and a command that must succeed inside.
CAN = [
    ("the guides are there", "kachel doc guide language | grep -q . && kachel doc kachel/niri | grep -q ."),
    ("a program is checked", "kachel check ."),
    ("a headless shell with a fake answers inspect, record and the MCP server", """
        kachel run --headless --inspect-socket /tmp/s --fake time=clock.json . > /tmp/run 2>&1 & pid=$!
        for _ in $(seq 100); do kachel inspect --socket /tmp/s tree > /tmp/tree 2>/dev/null && break; sleep 0.1; done
        ok=0; grep -q hello /tmp/tree || ok=1
        kachel inspect --socket /tmp/s record do=click surface=bar-HEADLESS-1 node=#row --out /tmp/strip.png > /tmp/record 2>&1; [ -s /tmp/strip.png ] || ok=1
        printf '%s\\n' \\
          '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}' \\
          '{"jsonrpc":"2.0","method":"notifications/initialized"}' \\
          '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"tree","arguments":{}}}' | kachel mcp --socket /tmp/s > /tmp/mcp 2>&1
        grep -q goodbye /tmp/mcp || ok=1
        kill $pid; [ $ok = 0 ] || { cd /tmp; tail -n 20 run tree record mcp; false; }"""),
]
# What it shows, and a command that must print nothing inside.
CANNOT = [
    ("the repository and the real home", "ls -d {repo} {home} 2>/dev/null"),
    ("sources, ADRs, examples or derivations, in the store or elsewhere", "find / \\( -path /proc -o -path /dev -o -path /sys \\) -prune -o "
     "\\( -path '*crates/kachel*' -o -name '0123-the-validation-shell*' -o -path '*examples/bar*' -o -name '*.drv' \\) -print 2>/dev/null"),
    ("another kachel than the packaged one", "ls /nix/store | grep -i kachel | grep -vxF {kachel}"),
    ("the Nix daemon and its tools", "ls -d /nix/var 2>/dev/null; command -v nix nix-store nix-build"),
    ("git, gh, ssh, or a token", "command -v git gh ssh; env | cut -d= -f1 | grep -iE 'token|github|auth|key'; find /home -name '*credentials*'"),
    ("sockets and variables of the session", "find /run /tmp -type s; env | cut -d= -f1 | grep -E 'WAYLAND|DBUS|NIRI'"),
    ("the network", "tail -n +3 /proc/net/dev | grep -v ' lo:'"),
]


def test():
    bad, repo, home = 0, checkout(), Path.home()
    with tempfile.TemporaryDirectory(prefix="prompt-sandbox-") as tmp:
        box = Path(tmp)
        (box / "home").mkdir()
        shutil.copytree(repo / "tests/prompt_sandbox", box / "prompt")
        package(box)

        def script(text):
            return inside(box, ["bash", "-c", text], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=60)

        for what, text in CAN:
            r = script(text)
            bad += r.returncode != 0
            print(f"FAILED can: {what}\n{r.stdout}" if r.returncode else f"ok     can: {what}")
        names = {"repo": repo, "home": home, "kachel": os.path.basename(os.path.realpath(box / "kachel"))}
        for what, text in CANNOT:
            r = script(text.format(**names))
            bad += bool(r.stdout.strip())
            print(f"FAILED cannot: {what}\n{r.stdout}" if r.stdout.strip() else f"ok     cannot: {what}")
    sys.exit(1 if bad else 0)


p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
sub = p.add_subparsers(dest="do", required=True)
for c in ("new", "update", "take", "exec"):
    sub.add_parser(c).add_argument("name")
sub.choices["exec"].add_argument("cmd", nargs=argparse.REMAINDER)
runs = sub.add_parser("run")
runs.add_argument("name")
runs.add_argument("order")
sub.add_parser("test")
a = p.parse_args()
if a.do == "new":
    new(a.name)
elif a.do == "update":
    package(sandbox(a.name))
    print(os.path.realpath(sandbox(a.name) / "kachel"))
elif a.do == "take":
    take(a.name)
elif a.do == "run":
    run(a.name, a.order)
elif a.do == "exec":
    cmd = a.cmd[1:] if a.cmd[:1] == ["--"] else a.cmd
    sys.exit(inside(sandbox(a.name), cmd or ["bash"]).returncode)
else:
    test()
