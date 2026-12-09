"""Relais HTTP du banc e2e : transmet tout à la passerelle, et exécute une commande juste
avant de transmettre la première demande d'objets (POST …/git-upload-pack).

Usage : pause-proxy.py <adresse de la passerelle> <fichier où écrire le port> <commande shell>
Journal (sortie d'erreur) : une ligne par requête, et « HOOK » quand la commande a tourné.
"""
import http.client
import subprocess
import sys
import threading
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TARGET = urllib.parse.urlsplit(sys.argv[1])
PORT_FILE, HOOK = sys.argv[2], sys.argv[3]
lock = threading.Lock()
hook_done = False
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
        global hook_done
        data = self.body()
        if self.command == "POST" and self.path.split("?")[0].endswith("/git-upload-pack"):
            with lock:
                if not hook_done:
                    hook_done = True
                    rc = subprocess.call(HOOK, shell=True)
                    log(f"HOOK rc={rc}")
        conn = http.client.HTTPConnection(TARGET.hostname, TARGET.port, timeout=120)
        headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP}
        conn.request(self.command, self.path, body=data, headers=headers)
        resp = conn.getresponse()
        payload = resp.read()
        log(f"{self.command} {self.path} -> {resp.status}")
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
