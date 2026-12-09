#!/usr/bin/env python3
"""Faux émetteur OIDC instrumenté du banc de sécurité (remediation-plan.md § 8.4, bloc JWT).

Reprend l'autorité de test et la clé de signature de tests/e2e/oidc/mock-idp.py (sans le
modifier), et ajoute :
- un journal des requêtes reçues (<work>/requests.log, une ligne par chemin) ;
- un mode lu à chaque requête dans <work>/mode : `normal`, `big` (JWKS de 5 Mio),
  `hang` (aucune réponse pendant 30 s).

Usage :
  idp.py serve <work> <ready.json>
  idp.py sign <work> <claims json> [kid] [clé PEM]
"""
import http.server
import importlib.util
import json
import os
import pathlib
import signal
import ssl
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("mock_idp", HERE.parent / "oidc" / "mock-idp.py")
mock = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mock)


def serve(work: pathlib.Path, ready_file: pathlib.Path):
    ca_crt, tls_key, tls_crt, signing_pem, jwk = mock.init_pki(work)
    log = work / "requests.log"
    log.write_text("")
    mode_file = work / "mode"
    mode_file.write_text("normal")
    state = {"issuer": ""}
    lock = threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def _send(self, status: int, raw: bytes):
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self):
            with lock:
                with log.open("a") as f:
                    f.write(self.path + "\n")
            mode = mode_file.read_text().strip()
            if mode == "hang":
                time.sleep(30)
                return
            if self.path == "/.well-known/openid-configuration":
                iss = state["issuer"]
                body = {"issuer": iss, "jwks_uri": f"{iss}/jwks.json"}
                self._send(200, json.dumps(body).encode())
            elif self.path == "/jwks.json":
                if mode == "big":
                    pad = "A" * (5 * 1024 * 1024)
                    raw = json.dumps({"keys": [jwk], "pad": pad}).encode()
                else:
                    raw = json.dumps({"keys": [jwk]}).encode()
                self._send(200, raw)
            else:
                self._send(404, b'{"error":"not_found"}')

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(certfile=str(tls_crt), keyfile=str(tls_key))
    srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
    port = srv.server_address[1]
    state["issuer"] = f"https://127.0.0.1:{port}"
    threading.Thread(target=srv.serve_forever, daemon=True).start()

    tmp = ready_file.with_suffix(".tmp")
    tmp.write_text(json.dumps({
        "issuer": state["issuer"],
        "ca_cert": str(ca_crt),
        "signing_pem": str(signing_pem),
        "public_pem": str(work / "public.pem"),
    }))
    os.system(f"openssl rsa -in '{signing_pem}' -pubout -out '{work / 'public.pem'}' 2>/dev/null")
    os.replace(tmp, ready_file)

    stop = threading.Event()
    signal.signal(signal.SIGTERM, lambda *_: stop.set())
    signal.signal(signal.SIGINT, lambda *_: stop.set())
    stop.wait()
    srv.shutdown()


def main():
    cmd = sys.argv[1]
    if cmd == "serve":
        serve(pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3]))
    elif cmd == "sign":
        work = pathlib.Path(sys.argv[2])
        claims = json.loads(sys.argv[3])
        kid = sys.argv[4] if len(sys.argv) > 4 else "k1"
        key = pathlib.Path(sys.argv[5]) if len(sys.argv) > 5 else work / "signing.pem"
        print(mock.sign_jwt(key, claims, kid))
    else:
        raise SystemExit(f"commande inconnue : {cmd}")


if __name__ == "__main__":
    main()
