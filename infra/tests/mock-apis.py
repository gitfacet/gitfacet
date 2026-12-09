#!/usr/bin/env python3
"""Faux services pour l'essai à blanc de l'infrastructure (infra/tests/dry-run.sh).

    mock-apis.py serve <dossier> <fichier prêt>

Démarre trois serveurs HTTP sur des ports libres de 127.0.0.1 :

- Railway (POST /graphql/v2) : projets, environnements, services, variables, volumes, accès
  réseau et domaines, en mémoire. Répond aux opérations nommées utilisées par
  create-tfstate-db.sh, railway-ids.sh et railway-domain-status.sh ; toute autre : `errors`.
- GoDaddy v3 (/v3/domains/zones/{zone}/dns-records[/{recordId}]) : règles réelles (filtres,
  pagination, ttl 600–86 400, pas de CNAME sur @, CNAME en double → 409, pas de lecture par
  identifiant).
- Clerk (/v1/oauth_applications/{id}, /v1/sessions…) : PATCH de pkce_required et
  redirect_uris ; MOCK_CLERK_IGNORE_PKCE=1 (ou le fichier <dossier>/clerk_ignore_pkce)
  fait ignorer pkce_required.

Chaque appel est noté dans <dossier>/calls.jsonl (jamais l'en-tête Authorization). Les
adresses sont écrites dans le fichier prêt (JSON). Bibliothèque standard seulement.
"""

import json
import os
import re
import sys
import threading
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

LOCK = threading.Lock()
STATE_DIR = "."


def log_call(entry):
    with LOCK:
        with open(os.path.join(STATE_DIR, "calls.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(entry, ensure_ascii=False) + "\n")


def new_id():
    return str(uuid.uuid4())


class Base(BaseHTTPRequestHandler):
    service = "?"

    def log_message(self, *_):  # silencieux
        pass

    def body(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n) if n else b""
        try:
            return json.loads(raw) if raw else None
        except ValueError:
            return None

    def reply(self, status, payload=None):
        data = b"" if payload is None else json.dumps(payload).encode()
        self.send_response(status)
        if payload is not None:
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if data:
            self.wfile.write(data)

    def authorized(self):
        auth = self.headers.get("Authorization", "")
        if not auth.startswith("Bearer ") or len(auth) <= len("Bearer "):
            self.reply(401, {"message": "Authorization manquant"})
            return False
        return True


# --------------------------------------------------------------------------- Railway

RAILWAY = {"projects": {}, "volumes": {}, "tcp": {}, "deployments": {}, "variables": {}, "domains": {}}
OP_RE = re.compile(r"^\s*(query|mutation)\s+(\w+)")


def edges(items):
    return {"edges": [{"node": i} for i in items]}


def project_view(p):
    return {
        "id": p["id"],
        "name": p["name"],
        "environments": edges([{"id": e["id"], "name": e["name"]} for e in p["environments"]]),
        "services": edges([{"id": s["id"], "name": s["name"]} for s in p["services"]]),
    }


def find_service(service_id):
    for p in RAILWAY["projects"].values():
        for s in p["services"]:
            if s["id"] == service_id:
                return p, s
    return None, None


def railway_op(op, v):
    st = RAILWAY
    if op == "Projects":
        ps = [p for p in st["projects"].values() if p["workspaceId"] == v["ws"]]
        return {"projects": edges([project_view(p) for p in ps])}
    if op == "ProjectCreate":
        i = v["input"]
        p = {
            "id": new_id(),
            "name": i["name"],
            "workspaceId": i.get("workspaceId"),
            "environments": [{"id": new_id(), "name": i.get("defaultEnvironmentName", "production")}],
            "services": [],
        }
        st["projects"][p["id"]] = p
        return {"projectCreate": project_view(p)}
    if op == "ServiceCreate":
        i = v["input"]
        p = st["projects"].get(i["projectId"])
        if not p:
            raise ValueError("Project not found")
        s = {"id": new_id(), "name": i["name"], "image": (i.get("source") or {}).get("image")}
        p["services"].append(s)
        st["variables"][(i.get("environmentId"), s["id"])] = dict(i.get("variables") or {})
        return {"serviceCreate": {"id": s["id"]}}
    if op == "ProjectVolumes":
        vols = [x for x in st["volumes"].values() if x["projectId"] == v["id"]]
        return {"project": {"volumes": edges([
            {"id": x["id"], "volumeInstances": edges([{"serviceId": x["serviceId"], "environmentId": x["environmentId"]}])}
            for x in vols
        ])}}
    if op == "VolumeCreate":
        i = v["input"]
        x = {"id": new_id(), **{k: i[k] for k in ("projectId", "environmentId", "serviceId", "mountPath")}}
        st["volumes"][x["id"]] = x
        return {"volumeCreate": {"id": x["id"]}}
    if op == "TcpProxies":
        return {"tcpProxies": st["tcp"].get((v["e"], v["s"]), [])}
    if op == "TcpProxyCreate":
        i = v["input"]
        t = {"id": new_id(), "domain": "tfstate.proxy.rlwy.test", "proxyPort": 54321, "applicationPort": i["applicationPort"]}
        st["tcp"].setdefault((i["environmentId"], i["serviceId"]), []).append(t)
        return {"tcpProxyCreate": t}
    if op == "Deployments":
        i = v["input"]
        ds = st["deployments"].get((i["environmentId"], i["serviceId"]), [])
        return {"deployments": edges(ds[:1])}
    if op == "ServiceInstanceDeployV2":
        d = {"id": new_id(), "status": "SUCCESS"}
        st["deployments"].setdefault((v["e"], v["s"]), []).insert(0, d)
        return {"serviceInstanceDeployV2": d["id"]}
    if op == "Variables":
        return {"variables": st["variables"].get((v["e"], v["s"]), {})}
    if op == "Domains":
        _, s = find_service(v["s"])
        if not s:
            raise ValueError("Service not found")
        return {"domains": {"customDomains": st["domains"].get((v["e"], v["s"]), [])}}
    raise ValueError(f"opération non simulée : {op}")


class Railway(Base):
    service = "railway"

    def do_POST(self):
        if urlsplit(self.path).path != "/graphql/v2":
            return self.reply(404, {"message": "not found"})
        if not self.authorized():
            return None
        req = self.body() or {}
        m = OP_RE.match(req.get("query", ""))
        kind, op = (m.group(1), m.group(2)) if m else ("?", "?")
        log_call({"service": "railway", "method": "POST", "kind": kind, "operation": op})
        try:
            with LOCK:
                data = railway_op(op, req.get("variables") or {})
            return self.reply(200, {"data": data})
        except (KeyError, ValueError) as e:
            return self.reply(200, {"data": None, "errors": [{"message": str(e)}]})


# --------------------------------------------------------------------------- GoDaddy v3

GODADDY = {}  # zone -> liste d'enregistrements
GD_RE = re.compile(r"^/v3/domains/zones/([^/]+)/dns-records(?:/([^/]+))?$")
GD_TYPES = {"A", "AAAA", "CNAME", "MX", "TXT", "NS", "SRV", "SOA", "CAA"}


def gd_validate(rec, zone_records, exclude_id=None):
    for k in ("name", "type", "data", "ttl"):
        if k not in rec:
            return 422, {"code": "INVALID_BODY", "message": f"champ {k} obligatoire"}
    if rec["type"] not in GD_TYPES:
        return 422, {"code": "INVALID_BODY", "message": "type inconnu"}
    if not isinstance(rec["ttl"], int) or not 600 <= rec["ttl"] <= 86400:
        return 422, {"code": "INVALID_BODY", "message": "ttl doit être entre 600 et 86400"}
    if rec["type"] == "CNAME" and rec["name"] == "@":
        return 422, {"code": "INVALID_BODY", "message": "CNAME interdit à la racine"}
    if rec["type"] == "CNAME":
        for r in zone_records:
            if r["recordId"] != exclude_id and r["name"] == rec["name"] and r["type"] == "CNAME":
                return 409, {"code": "DUPLICATE_RECORD", "message": "CNAME déjà présent"}
    return None


class GoDaddy(Base):
    service = "godaddy"

    def route(self, method):
        u = urlsplit(self.path)
        log_call({"service": "godaddy", "method": method, "path": u.path, "query": u.query})
        if not self.authorized():
            return None
        m = GD_RE.match(u.path)
        if not m:
            return self.reply(404, {"code": "NOT_FOUND"})
        zone, rid = m.group(1), m.group(2)
        with LOCK:
            recs = GODADDY.setdefault(zone, [])
            if method == "GET":
                if rid:  # pas de lecture par identifiant dans l'API réelle
                    return self.reply(404, {"code": "NOT_FOUND"})
                q = parse_qs(u.query)
                items = [r for r in recs
                         if ("type" not in q or r["type"] == q["type"][0])
                         and ("name" not in q or r["name"] == q["name"][0])]
                size = min(int(q.get("pageSize", ["20"])[0]), 100)
                page = int(q.get("page", ["1"])[0])
                chunk = items[(page - 1) * size: page * size]
                links = [{"rel": "self", "href": u.path}]
                if page * size < len(items):
                    links.append({"rel": "next", "href": f"{u.path}?page={page + 1}&pageSize={size}"})
                return self.reply(200, {"items": chunk, "links": links})
            if method == "POST" and not rid:
                rec = self.body() or {}
                err = gd_validate(rec, recs)
                if err:
                    return self.reply(*err)
                rec = {k: rec[k] for k in ("name", "type", "data", "ttl")}
                rec["recordId"] = new_id()
                recs.append(rec)
                return self.reply(201, rec)
            if method == "PUT" and rid:
                cur = next((r for r in recs if r["recordId"] == rid), None)
                if not cur:
                    return self.reply(404, {"code": "NOT_FOUND"})
                rec = self.body() or {}
                err = gd_validate(rec, recs, exclude_id=rid)
                if err:
                    return self.reply(*err)
                cur.update({k: rec[k] for k in ("name", "type", "data", "ttl")})
                return self.reply(200, cur)
            if method == "DELETE" and rid:
                cur = next((r for r in recs if r["recordId"] == rid), None)
                if not cur:
                    return self.reply(404, {"code": "NOT_FOUND"})
                recs.remove(cur)
                return self.reply(204)
        return self.reply(405, {"code": "METHOD_NOT_ALLOWED"})

    def do_GET(self):
        self.route("GET")

    def do_POST(self):
        self.route("POST")

    def do_PUT(self):
        self.route("PUT")

    def do_DELETE(self):
        self.route("DELETE")


# --------------------------------------------------------------------------- Clerk

CLERK_APPS = {
    app_id: {"id": app_id, "object": "oauth_application", "public": True,
             "pkce_required": False, "redirect_uris": [], "callback_url": "http://127.0.0.1/callback"}
    for app_id in ("oa_dryrun", "oa_dryrun_ignore", "oa_dryrun_private")
}
CLERK_APPS["oa_dryrun_private"]["public"] = False
CLERK_SESSIONS = {}


def ignore_pkce():
    return os.environ.get("MOCK_CLERK_IGNORE_PKCE") == "1" or os.path.exists(
        os.path.join(STATE_DIR, "clerk_ignore_pkce"))


class Clerk(Base):
    service = "clerk"

    def route(self, method):
        path = urlsplit(self.path).path
        log_call({"service": "clerk", "method": method, "path": path})
        if not self.authorized():
            return None
        m = re.match(r"^/v1/oauth_applications/([^/]+)$", path)
        with LOCK:
            if m:
                app = CLERK_APPS.get(m.group(1))
                if not app:
                    return self.reply(404, {"errors": [{"code": "resource_not_found"}]})
                if method == "GET":
                    return self.reply(200, app)
                if method == "PATCH":
                    b = self.body() or {}
                    if "redirect_uris" in b:
                        app["redirect_uris"] = list(b["redirect_uris"])
                    if "pkce_required" in b and not ignore_pkce():
                        app["pkce_required"] = bool(b["pkce_required"])
                    return self.reply(200, app)
            if method == "POST" and path == "/v1/sessions":
                b = self.body() or {}
                s = {"id": "sess_" + uuid.uuid4().hex[:12], "user_id": b.get("user_id")}
                CLERK_SESSIONS[s["id"]] = s
                return self.reply(200, s)
            m = re.match(r"^/v1/sessions/([^/]+)/tokens/([^/]+)$", path)
            if method == "POST" and m and m.group(1) in CLERK_SESSIONS:
                return self.reply(200, {"object": "token", "jwt": "dryrun." + m.group(2) + ".jwt"})
        return self.reply(404, {"errors": [{"code": "resource_not_found"}]})

    def do_GET(self):
        self.route("GET")

    def do_PATCH(self):
        self.route("PATCH")

    def do_POST(self):
        self.route("POST")


# --------------------------------------------------------------------------- démarrage

def serve(state_dir, ready_file):
    global STATE_DIR
    STATE_DIR = state_dir
    os.makedirs(state_dir, exist_ok=True)
    open(os.path.join(state_dir, "calls.jsonl"), "a", encoding="utf-8").close()
    servers = {name: ThreadingHTTPServer(("127.0.0.1", 0), handler)
               for name, handler in (("railway", Railway), ("godaddy", GoDaddy), ("clerk", Clerk))}
    for s in servers.values():
        threading.Thread(target=s.serve_forever, daemon=True).start()
    port = {k: s.server_address[1] for k, s in servers.items()}
    urls = {
        "railway": f"http://127.0.0.1:{port['railway']}/graphql/v2",
        "godaddy": f"http://127.0.0.1:{port['godaddy']}/v3/domains",
        "clerk": f"http://127.0.0.1:{port['clerk']}",
    }
    tmp = ready_file + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(urls, f)
    os.replace(tmp, ready_file)
    threading.Event().wait()


def main(argv):
    if len(argv) != 4 or argv[1] != "serve":
        print("usage : mock-apis.py serve <dossier> <fichier prêt>", file=sys.stderr)
        return 64
    serve(argv[2], argv[3])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
