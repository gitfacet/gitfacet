"""Mock `web` control plane for the multi-tenant harness (SaaS plan interface I4).

    POST /api/internal/repo-token   {"user_id", "repo", "refresh"}  (Bearer INTERNAL_API_SECRET)
    GET  /api/health                200 {"ok":true} or 503

State (members, repos, tokens) is reloaded from STATE_FILE on every request; the harness
mutates it during the test. Every call is logged to CALLS_FILE (one JSON line, no token).
Responses strictly match interface I4:

    200 {"workspace_id","workspace_slug","repo","branch","token","expires_at"}
    400 {"error":"invalid_request","detail":"..."}
    401 {"error":"unauthorized"}
    403 {"error":"forbidden"}
    503 {"error":"unavailable"}

Tokens: `token` is the current token. If `cached_token` is present, it is returned while
`refresh` is false (simulating a warm `web` cache); `refresh: true` returns `token` and
clears `cached_token`.
"""

import datetime
import hashlib
import hmac
import json
import os
import re
import sys
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

STATE_FILE = os.environ.get("STATE_FILE", "/state/state.json")
CALLS_FILE = os.environ.get("CALLS_FILE", "/state/calls.log")
SECRET = os.environ.get("INTERNAL_API_SECRET", "")
USER_RE = re.compile(r"^user_[A-Za-z0-9]+$")
REPO_RE = re.compile(r"^[a-z0-9_.-]+/[a-z0-9_.-]+$")
LOCK = threading.Lock()
SEEN_NONCES = set()
PROVENANCE = {}


def load():
    with open(STATE_FILE, encoding="utf-8") as f:
        return json.load(f)


def save(state):
    tmp = STATE_FILE + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(state, f, indent=1)
    os.replace(tmp, STATE_FILE)


def log_call(entry):
    with open(CALLS_FILE, "a", encoding="utf-8") as f:
        f.write(json.dumps(entry, sort_keys=True) + "\n")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        sys.stderr.write("control: %s\n" % (fmt % args))

    def reply(self, code, body):
        data = json.dumps(body, separators=(",", ":")).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path != "/api/health":
            self.reply(404, {"error": "not_found"})
            return
        healthy = load().get("health", True)
        self.reply(200 if healthy else 503, {"ok": True} if healthy else {"error": "unavailable"})

    def do_POST(self):
        if self.path not in ("/api/internal/repo-token", "/api/internal/ci/branch-pushers", "/api/internal/ci/dispatch"):
            self.reply(404, {"error": "not_found"})
            return
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if 0 < length <= 65536 else b""
        auth = self.headers.get("Authorization") or ""
        entry = {"forwarded": self.headers.get("X-Forwarded-For") is not None}
        with LOCK:
            code, body = self.decide(auth, raw, entry)
            entry["status"] = code
            log_call(entry)
        self.reply(code, body)

    def decide(self, auth, raw, entry):
        expected = "Bearer " + SECRET
        if not SECRET or not hmac.compare_digest(auth.encode(), expected.encode()):
            return 401, {"error": "unauthorized"}
        if self.path != "/api/internal/repo-token":
            timestamp = self.headers.get("X-GitFacet-Timestamp")
            nonce = self.headers.get("X-GitFacet-Nonce")
            signature = self.headers.get("X-GitFacet-Signature")
            if not timestamp or not nonce or not signature:
                return 401, {"error": "unauthorized"}
            try:
                ts = int(timestamp)
            except ValueError:
                return 401, {"error": "unauthorized"}
            if abs(int(time.time()) - ts) > 60 or not re.fullmatch(r"[A-Za-z0-9_-]{1,128}", nonce):
                return 401, {"error": "unauthorized"}
            parsed = urllib.parse.urlsplit(self.path)
            canonical = f"POST\n{parsed.path}{('?' + parsed.query) if parsed.query else ''}\n{timestamp}\n{nonce}\n{hashlib.sha256(raw).hexdigest()}"
            want = "sha256=" + hmac.new(SECRET.encode(), canonical.encode(), hashlib.sha256).hexdigest()
            if not hmac.compare_digest(signature, want) or nonce in SEEN_NONCES:
                return 401, {"error": "unauthorized"}
            SEEN_NONCES.add(nonce)
        try:
            req = json.loads(raw)
            if self.path != "/api/internal/repo-token":
                envelope = req
                request = envelope.get("request", envelope)
                if not isinstance(envelope, dict) or not isinstance(request, dict):
                    return 400, {"error": "invalid_request"}
                if envelope.get("iss") and envelope.get("iss") != state_issuer(load()):
                    return 404, {"error": "not_found"}
                entry.update({"path": self.path, "workspace": envelope.get("workspace"), "repo": envelope.get("repo")})
                if self.path.endswith("/branch-pushers"):
                    entry["commits"] = request.get("commits", [])
                    entry["pusher_identity"] = request.get("pusher_identity")
                    entry["action"] = request.get("action", "record")
                    key = (envelope.get("workspace"), envelope.get("repo"))
                    if request.get("action", "record") == "rollback":
                        for commit in request.get("commits", []):
                            PROVENANCE.pop((key, commit), None)
                        return 200, {"ok": True, "rolled_back": len(request.get("commits", []))}
                    inserted = []
                    for commit in request.get("commits", []):
                        if (key, commit) not in PROVENANCE:
                            PROVENANCE[(key, commit)] = request.get("pusher_identity")
                            inserted.append(commit)
                    return 200, {"ok": True, "inserted": inserted}
                entry["trigger_event"] = request.get("trigger_event")
                entry["head_sha"] = request.get("head_sha")
                return 200, {"ok": True}
            user, repo = req["user_id"], req["repo"]
            refresh = req.get("refresh", False)
        except (ValueError, KeyError, TypeError):
            return 400, {"error": "invalid_request", "detail": "unreadable body"}
        entry.update({"user_id": user, "repo": repo, "refresh": refresh})
        if not isinstance(user, str) or not USER_RE.match(user):
            return 400, {"error": "invalid_request", "detail": "user_id"}
        if not isinstance(repo, str) or not REPO_RE.match(repo):
            return 400, {"error": "invalid_request", "detail": "repo"}
        if not isinstance(refresh, bool):
            return 400, {"error": "invalid_request", "detail": "refresh"}
        state = load()
        if state.get("unavailable"):
            return 503, {"error": "unavailable"}
        info = state.get("repos", {}).get(repo)
        orgs = state.get("members", {}).get(user, [])
        if not info or not info.get("enabled", True) or info["org"] not in orgs:
            return 403, {"error": "forbidden"}
        if refresh or "cached_token" not in info:
            token = info["token"]
            if info.pop("cached_token", None) is not None:
                save(state)
        else:
            token = info["cached_token"]
        expires = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(hours=1)
        return 200, {
            "workspace_id": info["workspace_id"],
            "workspace_slug": info["slug"],
            "repo": repo,
            "branch": info.get("branch", "main"),
            "token": token,
            "expires_at": expires.strftime("%Y-%m-%dT%H:%M:%SZ"),
        }


def state_issuer(state):
    return state.get("issuer")


def main():
    port = int(os.environ.get("PORT", "8080"))
    ThreadingHTTPServer(("0.0.0.0", port), Handler).serve_forever()


if __name__ == "__main__":
    main()
