"""HTTP relay for the core suite (scenarios X15/X16) between gateway and upstream: forwards
everything, and executes a hook command before the first direct write (`POST .../git-receive-pack`
by default for X15) or, when prefixed with `PRE_REFS:`, before
`GET .../info/refs?service=git-receive-pack` for X16.

Usage: receive-pause.py <upstream URL> <port output file> <hook command file>
The command file is re-read on every request: if empty, nothing runs (the relay can be re-armed by
writing a new command). Log (stderr): one line per hook execution and forwarded request.
"""
import http.client
import os
import subprocess
import sys
import threading
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TARGET = urllib.parse.urlsplit(sys.argv[1])
PORT_FILE, HOOK_FILE = sys.argv[2], sys.argv[3]
lock = threading.Lock()
HOP = {"connection", "keep-alive", "transfer-encoding", "host", "content-length", "proxy-connection"}


def log(msg):
    sys.stderr.write(msg + "\n")
    sys.stderr.flush()


class Relay(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def body(self):
        if self.headers.get("Transfer-Encoding", "").lower() == "chunked":
            out = b""
            while True:
                size = int(self.rfile.readline().split(b";")[0].strip(), 16)
                if size == 0:
                    while self.rfile.readline() not in (b"\r\n", b"\n", b""):
                        pass
                    return out
                out += self.rfile.read(size)
                self.rfile.readline()
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(n) if n else b""

    def relay(self):
        data = self.body()
        path_only, _, query = self.path.partition("?")
        run_hook = False
        with lock:
            if os.path.exists(HOOK_FILE):
                with open(HOOK_FILE) as f:
                    hook = f.read().strip()
                if hook.startswith("PRE_REFS:"):
                    if self.command == "GET" and path_only.endswith("/info/refs") and "service=git-receive-pack" in query:
                        open(HOOK_FILE, "w").close()
                        hook = hook[len("PRE_REFS:"):].strip()
                        run_hook = True
                elif hook and self.command == "POST" and path_only.endswith("/git-receive-pack"):
                    open(HOOK_FILE, "w").close()
                    run_hook = True
                if run_hook and hook:
                    rc = subprocess.call(hook, shell=True)
                    log(f"HOOK rc={rc}")
        conn = http.client.HTTPConnection(TARGET.hostname, TARGET.port, timeout=300)
        headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP}
        conn.request(self.command, self.path, body=data, headers=headers)
        resp = conn.getresponse()
        payload = resp.read()
        log(f"{self.command} {self.path.split('?')[0][-40:]} -> {resp.status}")
        self.send_response(resp.status)
        for k, v in resp.getheaders():
            if k.lower() not in HOP:
                self.send_header(k, v)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)
        conn.close()

    do_GET = relay
    do_POST = relay


srv = ThreadingHTTPServer(("127.0.0.1", 0), Relay)
with open(PORT_FILE, "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
