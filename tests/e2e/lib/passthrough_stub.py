#!/usr/bin/env python3
"""Small Git Smart HTTP passthrough used only by the E2E self-test."""

import base64
import binascii
import http.client
import os
import re
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit


UPSTREAM = urlsplit(
    os.environ.get("UPSTREAM_REPO_URL", "http://127.0.0.1:80/private/depot.git")
)
UPSTREAM_TOKEN = os.environ.get("UPSTREAM_TOKEN", "jeton-de-service-amont")
PORT = int(os.environ.get("PORT", "8080"))
VALID_ID = re.compile(r"^[a-z0-9][a-z0-9._-]*$")


def upstream_connection():
    if UPSTREAM.scheme == "https":
        return http.client.HTTPSConnection(
            UPSTREAM.hostname, UPSTREAM.port or 443, timeout=5
        )
    return http.client.HTTPConnection(UPSTREAM.hostname, UPSTREAM.port or 80, timeout=5)


def upstream_headers(extra=None):
    token = base64.b64encode(f"svc:{UPSTREAM_TOKEN}".encode()).decode()
    headers = {
        "Authorization": f"Basic {token}",
        "Host": UPSTREAM.netloc,
    }
    if extra:
        headers.update(extra)
    return headers


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        self.forward()

    def do_HEAD(self):
        self.forward()

    def do_POST(self):
        self.forward()

    def parse_client_auth(self):
        header = self.headers.get("Authorization", "")
        scheme, separator, encoded = header.partition(" ")
        if scheme.lower() != "basic" or not separator:
            return None
        try:
            decoded = base64.b64decode(encoded, validate=True).decode("utf-8")
            user, password = decoded.split(":", 1)
        except (ValueError, UnicodeDecodeError, binascii.Error):
            return None
        if not user or (user != "x-access-token" and user != password):
            return None
        if not VALID_ID.fullmatch(password) or password == "anon":
            return None
        return password

    def send_unauthorized(self):
        self.send_response(401)
        self.send_header("WWW-Authenticate", 'Basic realm="gitfacet"')
        self.send_header("Content-Length", "0")
        self.end_headers()

    def read_chunked_body(self):
        chunks = []
        while True:
            line = self.rfile.readline()
            if not line:
                raise ConnectionError("unexpected end of chunked request")
            size_text = line.split(b";", 1)[0].strip()
            size = int(size_text, 16)
            if size == 0:
                while self.rfile.readline().strip():
                    pass
                return b"".join(chunks)
            chunk = self.rfile.read(size)
            if len(chunk) != size:
                raise ConnectionError("short chunked request")
            chunks.append(chunk)
            if self.rfile.read(2) != b"\r\n":
                raise ConnectionError("invalid chunk terminator")

    def read_request_body(self):
        if self.command != "POST":
            return None
        if self.headers.get("Transfer-Encoding", "").lower() == "chunked":
            return self.read_chunked_body()
        length = int(self.headers.get("Content-Length", "0"))
        return self.rfile.read(length)

    def ready(self):
        path = f"{UPSTREAM.path.rstrip('/')}/info/refs?service=git-upload-pack"
        connection = upstream_connection()
        try:
            connection.request("GET", path, headers=upstream_headers())
            response = connection.getresponse()
            response.read()
            return 200 <= response.status < 300
        except (OSError, http.client.HTTPException):
            return False
        finally:
            connection.close()

    def forward(self):
        if self.path == "/healthz":
            self.send_response(200)
            self.send_header("Content-Length", "2")
            self.end_headers()
            self.wfile.write(b"ok")
            return
        if self.path == "/ready":
            body = b"ok" if self.ready() else b"upstream unavailable"
            self.send_response(200 if body == b"ok" else 503)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return

        if self.parse_client_auth() is None:
            self.send_unauthorized()
            return

        body = self.read_request_body()
        incoming = urlsplit(self.path)
        upstream_path = incoming.path
        prefix = "/depot.git"
        if upstream_path == prefix or upstream_path.startswith(prefix + "/"):
            upstream_path = f"{UPSTREAM.path.rstrip('/')}{upstream_path[len(prefix):]}"
        if incoming.query:
            upstream_path += f"?{incoming.query}"

        excluded = {
            "host",
            "authorization",
            "content-length",
            "transfer-encoding",
            "connection",
        }
        request_headers = {
            key: value
            for key, value in self.headers.items()
            if key.lower() not in excluded
        }
        if body is not None:
            request_headers["Content-Length"] = str(len(body))
        request_headers.update(upstream_headers())

        connection = upstream_connection()
        try:
            connection.request(
                self.command, upstream_path, body=body, headers=request_headers
            )
            response = connection.getresponse()
            response_body = response.read()
        except (OSError, http.client.HTTPException):
            self.send_response(502)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        finally:
            connection.close()

        self.send_response(response.status, response.reason)
        hop_by_hop = {
            "connection",
            "keep-alive",
            "proxy-authenticate",
            "proxy-authorization",
            "te",
            "trailer",
            "transfer-encoding",
            "upgrade",
            "content-length",
        }
        for key, value in response.getheaders():
            if key.lower() not in hop_by_hop:
                self.send_header(key, value)
        self.send_header("Content-Length", str(len(response_body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(response_body)

    def log_message(self, fmt, *args):
        sys.stderr.write(fmt % args + "\n")


if __name__ == "__main__":
    ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
