#!/usr/bin/env python3
"""Measures the delay from a change of a file to its diagnostics in `kachel lsp` (ADR 0086, #203).

usage: scripts/lsp-delay.py KACHEL DIR [CHANGES]

Opens every `.kl` file of DIR, then changes `bar.kl` CHANGES times (default 30). Every second change adds a type error
at the end of the file, so each change moves the diagnostics and each one is published. Prints the median and the
maximum of the time from the change to the publication of its version, in milliseconds. The delay of the server is
`KACHEL_LSP_DELAY_MS` (default 100); run it with 0 for the comparison without the delay.
"""
import json
import os
import statistics
import subprocess
import sys
import time
from pathlib import Path


class Client:
    def __init__(self, kachel, root):
        self.proc = subprocess.Popen([kachel, "lsp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL)
        self.next_id = 1
        self.pending = []

    def send(self, message):
        body = json.dumps(message).encode()
        self.proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.proc.stdin.flush()

    def read(self):
        length = None
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise EOFError("the server ended")
            line = line.strip()
            if not line:
                break
            if line.lower().startswith(b"content-length:"):
                length = int(line.split(b":")[1])
        return json.loads(self.proc.stdout.read(length))

    def request(self, method, params):
        ident = self.next_id
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": ident, "method": method, "params": params})
        while True:
            message = self.read()
            if message.get("id") == ident:
                return message
            self.pending.append(message)

    def wait_publish(self, uri, version):
        for i, message in enumerate(self.pending):
            if message.get("method") == "textDocument/publishDiagnostics" and \
                    message["params"]["uri"] == uri and message["params"]["version"] == version:
                del self.pending[i]
                return
        while True:
            message = self.read()
            if message.get("method") == "textDocument/publishDiagnostics" and \
                    message["params"]["uri"] == uri and message["params"]["version"] == version:
                return
            self.pending.append(message)


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    kachel = os.path.abspath(sys.argv[1])
    root = Path(sys.argv[2]).resolve()
    changes = int(sys.argv[3]) if len(sys.argv) > 3 else 30
    bar = root / "bar.kl"
    base = bar.read_text()
    client = Client(kachel, root)
    client.request("initialize", {"processId": None, "rootUri": None, "capabilities": {},
                                  "initializationOptions": {"roots": [str(root)]}})
    client.send({"jsonrpc": "2.0", "method": "initialized", "params": {}})
    for path in sorted(root.glob("*.kl")):
        client.send({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
            "uri": path.as_uri(), "languageId": "kachel", "version": 1, "text": path.read_text()}}})
    uri = bar.as_uri()
    delays = []
    for i in range(changes):
        version = i + 2
        text = base + f"\n-- tick {i}\n" + ("fn tick_error(): int\n  true\nend\n" if i % 2 == 0 else "")
        start = time.perf_counter()
        client.send({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
            "textDocument": {"uri": uri, "version": version}, "contentChanges": [{"text": text}]}})
        client.wait_publish(uri, version)
        delays.append((time.perf_counter() - start) * 1000)
    client.request("shutdown", None)
    client.send({"jsonrpc": "2.0", "method": "exit"})
    client.proc.wait(timeout=20)
    delay = os.environ.get("KACHEL_LSP_DELAY_MS", "100")
    print(f"delay {delay} ms, {changes} changes of bar.kl")
    print(f"median {statistics.median(delays):.1f} ms, maximum {max(delays):.1f} ms")


if __name__ == "__main__":
    main()
