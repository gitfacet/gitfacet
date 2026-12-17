#!/usr/bin/env python3
"""Instrumented HTTP relay for the load and robustness suite (tests/e2e/run-load.sh).

Placed in front of a Git HTTP server (the local upstream, FacetEngine or the gateway), it forwards
every request as-is and:

  (a) injects a configurable latency per request, to simulate a remote host such as GitHub;
  (b) counts requests and bytes per request kind (info/refs, upload-pack, receive-pack, GraphQL),
      tracks requests in flight and records, per request, the longest silence seen by the client;
  (c) injects faults on writes: hold the response of a git-receive-pack AFTER the target applied
      it, or drop that response entirely.

Control API (never forwarded), JSON:
  GET  /__relay/stats    counters per kind, max in flight, totals
  GET  /__relay/log      one record per finished request
  POST /__relay/reset    zero counters and log (configuration kept)
  POST /__relay/config   merge settings: latency_ms, latency_ms_by_kind {kind: ms},
                         hold_receive_pack_s, drop_receive_pack (bool), fault_count (int, -1 =
                         every request, default -1), delay_before_receive_pack_s and
                         delay_before_info_refs_receive_s (seconds before forwarding, default 0)
Only test code talks to the control API; the relay is only published on 127.0.0.1.

Responses are relayed as they arrive (close-delimited), so keepalive bytes sent by the target
reach the client immediately and the measured silences are those a client would see.

Usage: relay.py <target base URL> [listen host:port]   (default 0.0.0.0:8080)
"""
import http.client
import json
import socket
import sys
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TARGET = urllib.parse.urlsplit(sys.argv[1])
LISTEN = sys.argv[2] if len(sys.argv) > 2 else "0.0.0.0:8080"
HOP = {"connection", "keep-alive", "transfer-encoding", "te", "trailer", "upgrade", "host",
       "content-length", "proxy-connection", "proxy-authorization", "proxy-authenticate"}
KINDS = ("info-refs-upload", "info-refs-receive", "upload-pack", "receive-pack", "graphql",
         "ready", "other")

lock = threading.Lock()
config = {"latency_ms": 0, "latency_ms_by_kind": {}, "hold_receive_pack_s": 0,
          "drop_receive_pack": False, "fault_count": -1,
          "delay_before_receive_pack_s": 0, "delay_before_info_refs_receive_s": 0}


def fresh_stats():
    return {"kinds": {k: {"requests": 0, "req_bytes": 0, "resp_bytes": 0} for k in KINDS},
            "in_flight": 0, "max_in_flight": 0,
            "in_flight_by_kind": {k: 0 for k in KINDS},
            "max_in_flight_by_kind": {k: 0 for k in KINDS},
            "faults_applied": 0, "since": time.time()}


stats = fresh_stats()
records = []


def kind_of(method, path):
    p = path.split("?", 1)[0]
    q = path.split("?", 1)[1] if "?" in path else ""
    if p == "/ready":
        return "ready"
    if p.endswith("/info/refs"):
        if "service=git-receive-pack" in q:
            return "info-refs-receive"
        return "info-refs-upload"
    if method == "POST" and p.endswith("/git-upload-pack"):
        return "upload-pack"
    if method == "POST" and p.endswith("/git-receive-pack"):
        return "receive-pack"
    if "/~/graphql/" in p:
        return "graphql"
    return "other"


def take_fault():
    """True if a receive-pack fault must be applied to this request (consumes one)."""
    with lock:
        n = config.get("fault_count", -1)
        if n == 0:
            return False
        if n > 0:
            config["fault_count"] = n - 1
        stats["faults_applied"] += 1
        return True


class Relay(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def read_body(self):
        if self.headers.get("Transfer-Encoding", "").lower() == "chunked":
            out = bytearray()
            while True:
                line = self.rfile.readline()
                if not line:
                    return bytes(out)
                size = int(line.split(b";")[0].strip() or b"0", 16)
                if size == 0:
                    while self.rfile.readline() not in (b"\r\n", b"\n", b""):
                        pass
                    return bytes(out)
                out += self.rfile.read(size)
                self.rfile.readline()
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(n) if n else b""

    def control(self):
        global stats, records
        path = self.path.split("?", 1)[0]
        if self.command == "GET" and path == "/__relay/stats":
            with lock:
                body = json.dumps(stats)
        elif self.command == "GET" and path == "/__relay/log":
            with lock:
                body = json.dumps(records)
        elif self.command == "POST" and path == "/__relay/reset":
            self.read_body()
            with lock:
                keep_flight = stats["in_flight"], dict(stats["in_flight_by_kind"])
                stats = fresh_stats()
                stats["in_flight"], stats["in_flight_by_kind"] = keep_flight
                records = []
            body = "{}"
        elif self.command == "POST" and path == "/__relay/config":
            data = json.loads(self.read_body() or b"{}")
            with lock:
                config.update(data)
                body = json.dumps(config)
        else:
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        raw = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def relay(self):
        if self.path.startswith("/__relay/"):
            return self.control()
        kind = kind_of(self.command, self.path)
        t0 = time.time()
        rec = {"kind": kind, "method": self.command, "path": self.path[:300], "start": t0,
               "status": 0, "req_bytes": 0, "resp_bytes": 0, "first_byte": None, "end": None,
               "max_gap": 0.0, "fault": None}
        with lock:
            stats["in_flight"] += 1
            stats["max_in_flight"] = max(stats["max_in_flight"], stats["in_flight"])
            stats["in_flight_by_kind"][kind] += 1
            stats["max_in_flight_by_kind"][kind] = max(stats["max_in_flight_by_kind"][kind],
                                                       stats["in_flight_by_kind"][kind])
            latency = config.get("latency_ms_by_kind", {}).get(kind, config.get("latency_ms", 0))
        try:
            self._relay(kind, rec, latency)
        finally:
            rec["end"] = time.time()
            with lock:
                stats["in_flight"] -= 1
                stats["in_flight_by_kind"][kind] -= 1
                k = stats["kinds"][kind]
                k["requests"] += 1
                k["req_bytes"] += rec["req_bytes"]
                k["resp_bytes"] += rec["resp_bytes"]
                records.append(rec)

    def _relay(self, kind, rec, latency):
        data = self.read_body()
        rec["req_bytes"] = len(data)
        if latency:
            time.sleep(latency / 1000.0)
        headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP}
        headers["Host"] = TARGET.netloc
        conn = http.client.HTTPConnection(TARGET.hostname, TARGET.port or 80, timeout=3600)
        last = time.time()
        try:
            delay_key = {"receive-pack": "delay_before_receive_pack_s",
                         "info-refs-receive": "delay_before_info_refs_receive_s"}.get(kind)
            delay_value = config.get(delay_key, 0) if delay_key else 0
            delay = float(delay_value or 0)
            if delay > 0 and take_fault():
                rec["fault"] = f"delay_before{'_adv' if kind == 'info-refs-receive' else ''} {delay_value}s"
                time.sleep(delay)
            conn.request(self.command, self.path, body=data if data else None, headers=headers)
            resp = conn.getresponse()
            fault = kind == "receive-pack" and (config.get("hold_receive_pack_s") or
                                                config.get("drop_receive_pack"))
            if fault and take_fault():
                # The target has applied the write once its whole response is read.
                payload = resp.read()
                rec["resp_bytes"] = len(payload)
                if config.get("drop_receive_pack"):
                    rec["fault"] = "drop"
                    rec["status"] = resp.status
                    self.close_connection = True
                    try:
                        self.connection.shutdown(socket.SHUT_RDWR)
                    except OSError:
                        pass
                    return
                hold = float(config.get("hold_receive_pack_s") or 0)
                rec["fault"] = f"hold {hold}s"
                time.sleep(hold)
                self.send_response(resp.status)
                for k, v in resp.getheaders():
                    if k.lower() not in HOP:
                        self.send_header(k, v)
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
                rec["status"] = resp.status
                rec["first_byte"] = time.time()
                return
            self.send_response(resp.status)
            rec["status"] = resp.status
            for k, v in resp.getheaders():
                if k.lower() not in HOP:
                    self.send_header(k, v)
            self.send_header("Connection", "close")
            self.end_headers()
            self.close_connection = True
            while True:
                chunk = resp.read1(65536)
                if not chunk:
                    break
                now = time.time()
                if rec["first_byte"] is None:
                    rec["first_byte"] = now
                rec["max_gap"] = max(rec["max_gap"], now - last)
                last = now
                rec["resp_bytes"] += len(chunk)
                self.wfile.write(chunk)
                self.wfile.flush()
            rec["max_gap"] = max(rec["max_gap"], time.time() - last)
        except (OSError, http.client.HTTPException) as e:
            rec["fault"] = rec["fault"] or f"relay error: {type(e).__name__}"
            if rec["status"] == 0:
                try:
                    self.send_response(502)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                except OSError:
                    pass
                rec["status"] = 502
            self.close_connection = True
        finally:
            conn.close()

    do_GET = relay
    do_POST = relay


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 256


host, port = LISTEN.rsplit(":", 1)
srv = Server((host, int(port)), Relay)
sys.stderr.write(f"relay {LISTEN} -> {sys.argv[1]}\n")
srv.serve_forever()
