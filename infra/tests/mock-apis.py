#!/usr/bin/env python3
"""Mock services for the infrastructure dry run (infra/tests/dry-run.sh).

    mock-apis.py serve <dir> <ready-file>

Starts four HTTP servers on free ports on 127.0.0.1:

- Railway (POST /graphql/v2): projects, environments, services, variables, volumes, TCP proxies,
  and domains in memory. Answers the named operations used by create-tfstate-db.sh,
  railway-ids.sh, and railway-domain-status.sh; anything else returns `errors`. `Inventory`
  (railway-inventory.sh) returns the fixed INVENTORY answer for workspace "ws-inventory" and an
  authorization error for any other workspace.
- Cloudflare v4 (/client/v4/zones/{zone_id}…), the routes used by the cloudflare/cloudflare v5
  provider: zone, dns_records (CRUD, names returned fully qualified, CNAME allowed on "@",
  ttl 1 or 60–86 400, no proxied TXT, CNAME conflicts), settings/{ssl,always_use_https,
  min_tls_version} and rulesets (create, read, update, delete, phase entrypoint). The zone
  name is MOCK_CLOUDFLARE_ZONE (default dryrun.test); MOCK_CLOUDFLARE_ZONES ("<id>=<name>,…")
  names given zones otherwise. Cloudflare Pages (/client/v4/accounts/{account_id}/pages/
  projects…): projects (create, read, update, delete; subdomain <name>.pages.dev) and their
  custom domains (create, read, retry validation, delete; status "active").
- Railway destructions (dry-run step 11) are only planned: the terraform-community-providers
  provider always calls https://backboard.railway.app, which the egress sink refuses.
- Clerk (/v1/oauth_applications/{id}, /v1/sessions…): PATCH for pkce_required and
  redirect_uris; MOCK_CLERK_IGNORE_PKCE=1 (or the file <dir>/clerk_ignore_pkce)
  causes pkce_required to be ignored.
- Clerk Platform API (/v1/platform/applications…), on the same server: list (bare array), read
  (secret keys only with include_secret_keys=true), create an application or a production
  instance, domains, domain status and dns_check. The state lives in <dir>/platform.json (tests
  seed or reset it by writing the file); <dir>/platform_flags.json changes behaviour:
  create_status / instance_status (e.g. 402), bad_pk_host (production key names another host),
  dns_check_status (e.g. 409), complete_after_reads (status reads before DNS and certificates are
  complete, counted after the first dns_check; default 1), mail_status (default "complete").
  Calls are logged with their query string and request body; responses are never logged.
  create_id makes the next application creation return (and store) that id;
  app_without_instances drops "instances" from an application read.
- Clerk Backend API GET /v1/domains, answered for the instance of the secret key in the bearer:
  a key of <dir>/platform.json, or one mapped to a front-end URL in <dir>/clerk_backend_keys.json
  ({"<secret key>": "https://<front-end host>"}, or {"<secret key>": {"frontend_api_url": …,
  "is_satellite": <any JSON>}} to send an odd is_satellite); any other key gets 401. The key is
  never logged. The flag backend_503 (in platform_flags.json) answers that many requests with 503
  first.
- Egress sink: a proxy for HTTPS_PROXY/HTTP_PROXY that records and refuses every request, so a
  test can prove that no call left for a real service (GoDaddy, Railway…).

Every call is logged in <dir>/calls.jsonl (never the Authorization header). The URLs
are written to the ready file (JSON). Standard library only.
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

    def log_message(self, *_):  # silent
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
            self.reply(401, {"message": "missing Authorization"})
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


def orphan_file():
    return os.path.join(STATE_DIR, "railway_orphans.json")


def orphan_load():
    """Optional project fixture used by bootstrap recovery tests."""
    try:
        with open(orphan_file(), encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def orphan_save(project):
    tmp = orphan_file() + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(project, f, indent=1)
    os.replace(tmp, orphan_file())


# Fixed answer for railway-inventory.sh (dry-run step 15): one project with two environments, a
# custom domain and its DNS target, a service without instance, and an attached volume.
INVENTORY = {"projects": {"pageInfo": {"hasNextPage": False}, "edges": [{"node": {
    "id": "p-saas", "name": "gitfacet-saas", "createdAt": "2026-12-01T10:00:00.000Z",
    "services": edges([{"id": "s-web", "name": "web", "createdAt": "2026-12-01T10:01:00.000Z"},
                       {"id": "s-orphan", "name": "orphan", "createdAt": "2026-12-01T10:02:00.000Z"}]),
    "volumes": edges([{"id": "v-josh", "name": "josh-cache", "createdAt": "2026-12-01T10:03:00.000Z"}]),
    "environments": edges([
        {"id": "e-prod", "name": "production", "createdAt": "2026-12-01T10:00:00.000Z",
         "serviceInstances": edges([{
             "serviceId": "s-web", "serviceName": "web",
             "source": {"image": "ghcr.io/gitfacet/gitfacet-web:abc", "repo": None},
             "domains": {"serviceDomains": [{"domain": "web-production.up.railway.app"}],
                         "customDomains": [{"domain": "gitfacet.com", "status": {
                             "verified": True, "certificateStatus": "CERTIFICATE_STATUS_TYPE_VALID",
                             "dnsRecords": [{"fqdn": "gitfacet.com", "recordType": "DNS_RECORD_TYPE_CNAME",
                                             "requiredValue": "kwcn3rg7.up.railway.app",
                                             "currentValue": "kwcn3rg7.up.railway.app",
                                             "status": "DNS_RECORD_STATUS_PROPAGATED"}]}}]},
             "latestDeployment": {"status": "SUCCESS", "createdAt": "2026-12-10T08:00:00.000Z"}}]),
         "volumeInstances": edges([{"volumeId": "v-josh", "serviceId": "s-web", "mountPath": "/cache"}])},
        {"id": "e-staging", "name": "staging", "createdAt": "2026-12-01T10:00:00.000Z",
         "serviceInstances": edges([{
             "serviceId": "s-web", "serviceName": "web", "source": {"image": None, "repo": "gitfacet/gitfacet"},
             "domains": {"serviceDomains": [], "customDomains": []}, "latestDeployment": None}]),
         "volumeInstances": edges([])}]),
}}]}}


def railway_op(op, v):
    st = RAILWAY
    if op == "Inventory":
        if v.get("ws") != "ws-inventory":
            raise ValueError("Not Authorized")
        return INVENTORY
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
    if op == "ProjectOrphans":
        fixture = orphan_load()
        if fixture is not None:
            return {"project": fixture}
        p = st["projects"].get(v["projectId"])
        if not p:
            raise ValueError("Project not found")
        envs = []
        for e in p["environments"]:
            envs.append({"id": e["id"], "serviceInstances": edges([]), "volumeInstances": edges([])})
        return {"project": {"id": p["id"], "services": edges(p["services"]), "volumes": edges([]), "environments": edges(envs)}}
    if op == "ServiceDelete":
        fixture = orphan_load()
        if fixture is not None:
            if fixture.get("rejectDelete"):
                return {"serviceDelete": False}
            fixture["services"]["edges"] = [x for x in fixture.get("services", {}).get("edges", [])
                                              if x.get("node", {}).get("id") != v["id"]]
            orphan_save(fixture)
            return {"serviceDelete": True}
        p, service = find_service(v["id"])
        if not service:
            raise ValueError("Service not found")
        p["services"].remove(service)
        return {"serviceDelete": True}
    if op == "VolumeDelete":
        fixture = orphan_load()
        if fixture is not None:
            if fixture.get("rejectDelete"):
                return {"volumeDelete": False}
            fixture["volumes"]["edges"] = [x for x in fixture.get("volumes", {}).get("edges", [])
                                             if x.get("node", {}).get("id") != v["volumeId"]]
            orphan_save(fixture)
            return {"volumeDelete": True}
        st["volumes"].pop(v["volumeId"], None)
        return {"volumeDelete": True}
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
        if i["serviceId"].startswith("svc-failed"):  # railway-deploy-logs.sh: a failed deployment
            return {"deployments": edges([{"id": "dep-" + i["serviceId"], "status": "FAILED", "createdAt": CF_TS}])}
        if i["serviceId"].startswith("svc-status-"):  # svc-status-<STATUS>[-name]: latest deployment in that status
            status = i["serviceId"].split("-")[2]
            return {"deployments": edges([{"id": "dep-" + i["serviceId"], "status": status, "createdAt": CF_TS}])}
        ds = st["deployments"].get((i["environmentId"], i["serviceId"]), [])
        return {"deployments": edges(ds[:1])}
    if op in ("BuildLogs", "DeploymentLogs"):  # 150 lines, oldest first, at most `limit` of them
        kind = "build" if op == "BuildLogs" else "deploy"
        logs = [{"timestamp": CF_TS, "severity": "info", "message": f"{kind} line {n} of {v['deploymentId']}"} for n in range(1, 151)]
        logs[-1]["message"] = "Error: invalid configuration: GITFACET_CONTROL_URL is required\nsecond line"
        return {"buildLogs" if op == "BuildLogs" else "deploymentLogs": logs[-int(v.get("limit") or 500):]}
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
    raise ValueError(f"unmocked operation: {op}")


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


# --------------------------------------------------------------------------- Cloudflare v4

# Behaviour of the Cloudflare v4 API as used by the cloudflare/cloudflare v5 provider:
# every answer is wrapped in {success, errors, messages, result}; DNS record names are
# returned fully qualified; "@" means the zone apex (CNAME flattening is allowed there).
CF_ZONE_ID_DEFAULT = "0123456789abcdef0123456789abcdef"
CF_ZONES = {}  # zone id -> {"id", "name", "records": {id: rec}, "settings": {}, "rulesets": {}}
CF_TYPES = {"A", "AAAA", "CNAME", "MX", "TXT", "NS", "SRV", "CAA"}
CF_PROXIABLE = {"A", "AAAA", "CNAME"}
CF_SETTINGS = {
    "ssl": ("flexible", {"off", "flexible", "full", "strict"}),
    "always_use_https": ("off", {"on", "off"}),
    "min_tls_version": ("1.0", {"1.0", "1.1", "1.2", "1.3"}),
}
CF_RE = re.compile(r"^/client/v4/zones/([0-9a-f]{32})(/.*)?$")
CF_PAGES_RE = re.compile(r"^/client/v4/accounts/([0-9a-f]{32})/pages/projects(/.*)?$")
CF_TS = "2026-12-10T00:00:00.000000Z"


def cf_zone(zone_id):
    """Zones are created on first use; their name comes from MOCK_CLOUDFLARE_ZONE or dryrun.test."""
    z = CF_ZONES.get(zone_id)
    if z is None:
        names = dict(kv.split("=", 1) for kv in os.environ.get("MOCK_CLOUDFLARE_ZONES", "").split(",") if "=" in kv)
        z = {"id": zone_id, "name": names.get(zone_id, os.environ.get("MOCK_CLOUDFLARE_ZONE", "dryrun.test")),
             "records": {}, "settings": {k: v[0] for k, v in CF_SETTINGS.items()}, "rulesets": {}}
        CF_ZONES[zone_id] = z
    return z


def cf_ok(result, status=200):
    return status, {"success": True, "errors": [], "messages": [], "result": result}


def cf_err(status, code, message):
    return status, {"success": False, "errors": [{"code": code, "message": message}], "messages": [], "result": None}


def cf_fqdn(name, zone):
    name = name.rstrip(".").lower()
    if name in ("@", zone):
        return zone
    return name if name.endswith("." + zone) else f"{name}.{zone}"


def cf_record_check(z, body, exclude_id=None):
    for k in ("name", "type", "content"):
        if not body.get(k):
            return cf_err(400, 9005, f"{k} is required")
    if body["type"] not in CF_TYPES:
        return cf_err(400, 1004, "DNS Validation Error: unsupported type")
    ttl = body.get("ttl", 1)
    if not isinstance(ttl, int) or not (ttl == 1 or 60 <= ttl <= 86400):
        return cf_err(400, 9021, "Invalid TTL. Must be between 60 and 86400 seconds, or 1 for Automatic.")
    if body.get("proxied") and body["type"] not in CF_PROXIABLE:
        return cf_err(400, 9004, "This record type cannot be proxied.")
    fqdn = cf_fqdn(body["name"], z["name"])
    for r in z["records"].values():
        if r["id"] == exclude_id or r["name"] != fqdn:
            continue
        if body["type"] == "CNAME" or r["type"] == "CNAME":
            return cf_err(400, 81053, "An A, AAAA, or CNAME record with that host already exists.")
        if r["type"] == body["type"] and r["content"] == body["content"]:
            return cf_err(400, 81058, "An identical record already exists.")
    return None


def cf_record_store(z, body, rid=None, old=None):
    proxied = bool(body.get("proxied", False))
    rec = {
        "id": rid or uuid.uuid4().hex,
        "name": cf_fqdn(body["name"], z["name"]),
        "type": body["type"],
        "content": body["content"],
        "proxiable": body["type"] in CF_PROXIABLE,
        "proxied": proxied,
        # A proxied record always has an automatic TTL.
        "ttl": 1 if proxied else body.get("ttl", 1),
        "settings": body.get("settings") or {},
        "meta": {},
        "comment": body.get("comment"),
        "tags": body.get("tags") or [],
        "created_on": (old or {}).get("created_on", CF_TS),
        "modified_on": CF_TS,
    }
    z["records"][rec["id"]] = rec
    return rec


def cf_ruleset_store(z, body, rid=None, old=None):
    rules = []
    for r in body.get("rules") or []:
        r = dict(r)
        r.setdefault("id", uuid.uuid4().hex)
        r.setdefault("ref", r["id"])
        r.setdefault("enabled", True)
        r["version"] = "1"
        r["last_updated"] = CF_TS
        rules.append(r)
    rs = {
        "id": rid or uuid.uuid4().hex,
        "name": body.get("name", (old or {}).get("name", "default")),
        "description": body.get("description", (old or {}).get("description", "")),
        "kind": body.get("kind", (old or {}).get("kind", "zone")),
        "phase": body.get("phase", (old or {}).get("phase")),
        "rules": rules,
        "version": str(int((old or {}).get("version", "0")) + 1),
        "last_updated": CF_TS,
    }
    z["rulesets"][rs["id"]] = rs
    return rs


def cloudflare_route(method, zone_id, sub, query, body):
    z = cf_zone(zone_id)
    parts = [p for p in (sub or "").split("/") if p]
    if not parts:
        if method == "GET":
            return cf_ok({"id": z["id"], "name": z["name"], "status": "active", "paused": False,
                          "type": "full", "plan": {"id": "free", "name": "Free Website"}})
        return cf_err(405, 10000, "method not allowed")
    if parts[0] == "dns_records":
        if len(parts) == 1:
            if method == "GET":
                q = parse_qs(query)
                items = [r for r in z["records"].values()
                         if ("type" not in q or r["type"] == q["type"][0])
                         and ("name" not in q or r["name"] == cf_fqdn(q["name"][0], z["name"]))]
                return 200, {"success": True, "errors": [], "messages": [], "result": items,
                             "result_info": {"page": 1, "per_page": 100, "count": len(items), "total_count": len(items)}}
            if method == "POST":
                err = cf_record_check(z, body or {})
                return err or cf_ok(cf_record_store(z, body), 200)
            return cf_err(405, 10000, "method not allowed")
        cur = z["records"].get(parts[1])
        if cur is None:
            return cf_err(404, 81044, "Record does not exist.")
        if method == "GET":
            return cf_ok(cur)
        if method in ("PUT", "PATCH"):
            merged = body or {}
            if method == "PATCH":
                merged = {**cur, **merged}
            err = cf_record_check(z, merged, exclude_id=cur["id"])
            return err or cf_ok(cf_record_store(z, merged, rid=cur["id"], old=cur))
        if method == "DELETE":
            del z["records"][cur["id"]]
            return cf_ok({"id": cur["id"]})
        return cf_err(405, 10000, "method not allowed")
    if parts[0] == "settings" and len(parts) == 2:
        sid = parts[1]
        if sid not in CF_SETTINGS:
            return cf_err(404, 1003, f"Invalid setting {sid}")
        if method == "PATCH":
            value = (body or {}).get("value")
            if value not in CF_SETTINGS[sid][1]:
                return cf_err(400, 1007, f"Invalid value for zone setting {sid}")
            z["settings"][sid] = value
        elif method != "GET":
            return cf_err(405, 10000, "method not allowed")
        return cf_ok({"id": sid, "value": z["settings"][sid], "editable": True, "modified_on": CF_TS})
    if parts[0] == "rulesets":
        if len(parts) == 1:
            if method == "GET":
                return cf_ok([{k: v for k, v in rs.items() if k != "rules"} for rs in z["rulesets"].values()])
            if method == "POST":
                b = body or {}
                if b.get("kind") == "zone" and any(
                        rs["kind"] == "zone" and rs["phase"] == b.get("phase") for rs in z["rulesets"].values()):
                    return cf_err(400, 20217, "A similar configuration with rules already exists and overwriting will have unintended consequences.")
                if parse_qs(query).get("dry_run") == ["true"]:
                    # The provider validates a new ruleset at plan time: answer without storing.
                    return cf_ok(cf_ruleset_store({"rulesets": {}}, b))
                return cf_ok(cf_ruleset_store(z, b))
            return cf_err(405, 10000, "method not allowed")
        if parts[1] == "phases" and len(parts) == 4 and parts[3] == "entrypoint":
            cur = next((rs for rs in z["rulesets"].values() if rs["kind"] == "zone" and rs["phase"] == parts[2]), None)
            if method == "GET":
                return cf_ok(cur) if cur else cf_err(404, 10003, "Could not find entrypoint ruleset in the zone")
            if method == "PUT":
                return cf_ok(cf_ruleset_store(z, {**(body or {}), "kind": "zone", "phase": parts[2]},
                                              rid=cur["id"] if cur else None, old=cur))
            return cf_err(405, 10000, "method not allowed")
        cur = z["rulesets"].get(parts[1])
        if cur is None or len(parts) != 2:
            return cf_err(404, 10003, "Could not find ruleset")
        if method == "GET":
            return cf_ok(cur)
        if method == "PUT":
            store = z
            if parse_qs(query).get("dry_run") == ["true"]:
                # The provider validates an updated ruleset at plan time: answer without storing.
                store = {"rulesets": {}}
            return cf_ok(cf_ruleset_store(store, {**(body or {}), "kind": cur["kind"], "phase": cur["phase"]},
                                          rid=cur["id"], old=cur))
        if method == "DELETE":
            del z["rulesets"][cur["id"]]
            return 204, None
        return cf_err(405, 10000, "method not allowed")
    return cf_err(404, 7003, "No route for that URI")


# Cloudflare Pages: projects by account, then by name; a project's custom domains by name.
CF_PAGES = {}  # account id -> {project name: project}
CF_PAGES_DOMAINS = {}  # (account id, project name) -> {domain name: domain}
CF_PAGES_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,57}$")


def cf_pages_deployment_config(old=None):
    """Defaults the API fills in for an environment (preview or production) of a project."""
    return {
        "always_use_latest_compatibility_date": False,
        "build_image_major_version": 3,
        "compatibility_date": "2026-12-10",
        "compatibility_flags": [],
        "fail_open": True,
        "usage_model": "standard",
        **(old or {}),
    }


def cf_pages_project_store(account, body, old=None):
    old = old or {}
    name = old.get("name") or body["name"]
    build = {"build_caching": False, "build_command": "", "destination_dir": "", "root_dir": "",
             "web_analytics_tag": None, "web_analytics_token": None}
    build.update(old.get("build_config") or {})
    build.update(body.get("build_config") or {})
    dcs = old.get("deployment_configs") or {}
    new_dcs = body.get("deployment_configs") or {}
    p = {
        "id": old.get("id") or new_id(),
        "name": name,
        "subdomain": f"{name}.pages.dev",
        "domains": old.get("domains") or [f"{name}.pages.dev"],
        "production_branch": body.get("production_branch", old.get("production_branch")),
        "created_on": old.get("created_on", CF_TS),
        "build_config": build,
        "deployment_configs": {env: cf_pages_deployment_config({**(dcs.get(env) or {}), **(new_dcs.get(env) or {})})
                               for env in ("preview", "production")},
        "source": body.get("source", old.get("source")),
        "build_image_auto_upgrade": True,
        "framework": "",
        "framework_version": "",
        "uses_functions": False,
        "preview_script_name": "",
        "production_script_name": "",
        "latest_deployment": None,
        "canonical_deployment": None,
    }
    CF_PAGES.setdefault(account, {})[name] = p
    return p


def cf_pages_domain_view(account, project, d):
    return {**d, "project_name": project}


def cloudflare_pages_route(method, account, sub, body):
    projects = CF_PAGES.setdefault(account, {})
    parts = [p for p in (sub or "").split("/") if p]
    if not parts:
        if method == "GET":
            items = list(projects.values())
            return 200, {"success": True, "errors": [], "messages": [], "result": items,
                         "result_info": {"page": 1, "per_page": 100, "count": len(items), "total_count": len(items)}}
        if method == "POST":
            b = body or {}
            if not CF_PAGES_NAME_RE.match(b.get("name") or ""):
                return cf_err(400, 8000003, "A project name must be lowercase letters, digits and dashes.")
            if not b.get("production_branch"):
                return cf_err(400, 8000013, "production_branch is required")
            if b["name"] in projects:
                return cf_err(409, 8000002, "A project with this name already exists.")
            return cf_ok(cf_pages_project_store(account, b))
        return cf_err(405, 10000, "method not allowed")
    cur = projects.get(parts[0])
    if cur is None:
        return cf_err(404, 8000007, "Project not found. The specified project name does not match any of your existing projects.")
    domains = CF_PAGES_DOMAINS.setdefault((account, cur["name"]), {})
    if len(parts) == 1:
        if method == "GET":
            return cf_ok(cur)
        if method == "PATCH":
            b = {k: v for k, v in (body or {}).items() if k != "name"}
            return cf_ok(cf_pages_project_store(account, b, old=cur))
        if method == "DELETE":
            del projects[cur["name"]]
            CF_PAGES_DOMAINS.pop((account, cur["name"]), None)
            return cf_ok(None)
        return cf_err(405, 10000, "method not allowed")
    if parts[1] != "domains" or len(parts) > 3:
        return cf_err(404, 7003, "No route for that URI")
    if len(parts) == 2:
        if method == "GET":
            items = [cf_pages_domain_view(account, cur["name"], d) for d in domains.values()]
            return 200, {"success": True, "errors": [], "messages": [], "result": items,
                         "result_info": {"page": 1, "per_page": 100, "count": len(items), "total_count": len(items)}}
        if method == "POST":
            name = ((body or {}).get("name") or "").rstrip(".").lower()
            if not name:
                return cf_err(400, 8000039, "name is required")
            if name in domains:
                return cf_err(409, 8000018, "You have already added this custom domain.")
            d = {
                "id": new_id(),
                "domain_id": new_id(),
                "name": name,
                "status": "active",
                "certificate_authority": "google",
                "created_on": CF_TS,
                "zone_tag": next((z["id"] for z in CF_ZONES.values() if name == z["name"] or name.endswith("." + z["name"])), ""),
                "validation_data": {"method": "http", "status": "active", "error_message": None, "txt_name": None, "txt_value": None},
                "verification_data": {"status": "active", "error_message": None},
            }
            domains[name] = d
            if name not in cur["domains"]:
                cur["domains"].append(name)
            return cf_ok(cf_pages_domain_view(account, cur["name"], d))
        return cf_err(405, 10000, "method not allowed")
    d = domains.get(parts[2].lower())
    if d is None:
        return cf_err(404, 8000034, "Domain not found.")
    if method in ("GET", "PATCH"):  # PATCH retries the validation of the domain.
        return cf_ok(cf_pages_domain_view(account, cur["name"], d))
    if method == "DELETE":
        del domains[d["name"]]
        cur["domains"] = [x for x in cur["domains"] if x != d["name"]]
        return cf_ok(None)
    return cf_err(405, 10000, "method not allowed")


class Cloudflare(Base):
    service = "cloudflare"

    def route(self, method):
        u = urlsplit(self.path)
        body = self.body() if method in ("POST", "PUT", "PATCH") else None
        log_call({"service": "cloudflare", "method": method, "path": u.path, "query": u.query, "body": body})
        if not self.authorized():
            return None
        m = CF_RE.match(u.path)
        pm = CF_PAGES_RE.match(u.path)
        if not m and not pm:
            return self.reply(*cf_err(404, 7003, "No route for that URI"))
        with LOCK:
            if pm:
                status, payload = cloudflare_pages_route(method, pm.group(1), pm.group(2), body)
            else:
                status, payload = cloudflare_route(method, m.group(1), m.group(2), u.query, body)
        return self.reply(status, payload)

    def do_GET(self):
        self.route("GET")

    def do_POST(self):
        self.route("POST")

    def do_PUT(self):
        self.route("PUT")

    def do_PATCH(self):
        self.route("PATCH")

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


# --------------------------------------------------------------------------- Clerk Platform API

def platform_file(name):
    return os.path.join(STATE_DIR, name)


def platform_load(name, default):
    try:
        with open(platform_file(name), encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return default


def platform_save(state):
    tmp = platform_file("platform.json.tmp")
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(state, f, indent=1)
    os.replace(tmp, platform_file("platform.json"))


def b64_host(host):
    import base64
    return base64.b64encode((host + "$").encode()).decode().rstrip("=")


def platform_instance(env_type, host, flags):
    if env_type == "production" and flags.get("bad_pk_host"):
        host = "clerk.somewhere-else.test"
    kind = "live" if env_type == "production" else "test"
    return {"instance_id": "ins_" + uuid.uuid4().hex[:24], "environment_type": env_type,
            "publishable_key": f"pk_{kind}_" + b64_host(host),
            "secret_key": f"sk_{kind}_MOCKSECRET" + uuid.uuid4().hex}


def platform_domain(name, instance, mail_id=None):
    """A primary domain as Clerk describes it, DNS targets in Clerk's order (plus one optional)."""
    if mail_id is None:
        mail_id = "sopj5z5613w9" if name == "staging.gitfacet.com" else uuid.uuid4().hex[:12]
    targets = [
        ("clerk." + name, "CNAME", "frontend-api.clerk.services", True),
        ("accounts." + name, "CNAME", "accounts.clerk.services", True),
        ("clkmail." + name, "CNAME", f"mail.{mail_id}.clerk.services", True),
        ("clk._domainkey." + name, "CNAME", f"dkim1.{mail_id}.clerk.services", True),
        ("clk2._domainkey." + name, "CNAME", f"dkim2.{mail_id}.clerk.services", True),
        ("_dmarc." + name, "TXT", "v=DMARC1; p=none;", True),
        ("_optional-hint." + name, "TXT", "not-required", False),
    ]
    return {"object": "domain", "id": "dmn_" + uuid.uuid4().hex[:24], "name": name,
            "is_satellite": False, "is_provider_domain": False,
            "frontend_api_url": "https://clerk." + name, "accounts_portal_url": "https://accounts." + name,
            "instance": {"object": "instance", "id": instance["instance_id"], "environment_type": "production"},
            "dns_targets": [{"host": h, "value": v, "record_type": t, "required": r} for h, t, v, r in targets],
            "checks": 0, "reads": 0}


def platform_app_view(app, secrets):
    out = {"application_id": app["application_id"], "name": app["name"], "instances": []}
    for i in app["instances"]:
        v = {k: i[k] for k in ("instance_id", "environment_type", "publishable_key")}
        if secrets:
            v["secret_key"] = i["secret_key"]
        out["instances"].append(v)
    return out


def platform_new_app(name, domain, env_types, flags):
    app = {"application_id": "app_" + uuid.uuid4().hex[:24], "name": name, "instances": [], "domains": []}
    for t in env_types:
        if t == "development":
            app["instances"].append(platform_instance("development", name.lower().replace(" ", "-") + "-42.clerk.accounts.dev", flags))
        elif t == "production":
            inst = platform_instance("production", "clerk." + domain, flags)
            app["instances"].append(inst)
            app["domains"].append(platform_domain(domain, inst))
    return app


def backend_frontend_url(secret_key):
    """Front-end URL of the instance a secret key belongs to, or None."""
    mapped = platform_load("clerk_backend_keys.json", {})
    if secret_key in mapped:
        return mapped[secret_key]
    for app in platform_load("platform.json", {"apps": []})["apps"]:
        for i in app["instances"]:
            if i.get("secret_key") == secret_key:
                if i["environment_type"] == "production":
                    d = next((d for d in app["domains"] if d["instance"]["id"] == i["instance_id"]), None)
                    return d and d["frontend_api_url"]
                import base64
                b64 = i["publishable_key"].split("_", 2)[2]
                return "https://" + base64.b64decode(b64 + "=" * (-len(b64) % 4)).decode().rstrip("$")
    return None


def platform_route(method, path, query, body):
    state = platform_load("platform.json", {"apps": []})
    flags = platform_load("platform_flags.json", {})
    secrets = query.get("include_secret_keys", ["false"])[0] == "true"
    err404 = (404, {"errors": [{"code": "resource_not_found", "message": "not found"}]})
    if path == "/v1/platform/applications":
        if method == "GET":
            return 200, [platform_app_view(a, secrets) for a in state["apps"]]
        if method == "POST":
            if flags.get("create_status"):
                return flags["create_status"], {"errors": [{"code": "payment_required", "message": "Your current plan does not allow this", "long_message": "Upgrade your plan to create more production instances"}]}
            b = body or {}
            if not b.get("name"):
                return 422, {"errors": [{"code": "form_param_missing", "message": "name"}]}
            app = platform_new_app(b["name"], b.get("domain"), b.get("environment_types") or ["development"], flags)
            if flags.get("create_id"):
                app["application_id"] = flags["create_id"]
            state["apps"].append(app)
            platform_save(state)
            return 200, platform_app_view(app, True)
        return err404
    m = re.match(r"^/v1/platform/applications/([^/]+)(/.*)?$", path)
    if not m:
        return err404
    app = next((a for a in state["apps"] if a["application_id"] == m.group(1)), None)
    if app is None:
        return err404
    sub = m.group(2) or ""
    if sub == "" and method == "GET":
        view = platform_app_view(app, secrets)
        if flags.get("app_without_instances"):
            del view["instances"]
        return 200, view
    if sub == "/instances" and method == "POST":
        if flags.get("instance_status"):
            return flags["instance_status"], {"errors": [{"code": "payment_required", "message": "Your current plan does not allow this"}]}
        b = body or {}
        if any(i["environment_type"] == "production" for i in app["instances"]):
            return 422, {"errors": [{"code": "production_instance_exists", "message": "exists"}]}
        inst = platform_instance("production", "clerk." + b["domain"], flags)
        app["instances"].append(inst)
        app["domains"].append(platform_domain(b["domain"], inst))
        platform_save(state)
        return 201, {"instance_id": inst["instance_id"], "environment_type": "production"}
    if sub == "/domains" and method == "GET":
        view = [{k: v for k, v in d.items() if k not in ("checks", "reads")} for d in app["domains"]]
        return 200, {"data": view, "total_count": len(view)}
    m2 = re.match(r"^/domains/([^/]+)/(status|dns_check)$", sub)
    if m2:
        d = next((d for d in app["domains"] if m2.group(1) in (d["id"], d["name"])), None)
        if d is None:
            return err404
        if m2.group(2) == "dns_check" and method == "POST":
            d["checks"] += 1
            platform_save(state)
            code = flags.get("dns_check_status", 200)
            if code == 409:
                return 409, {"errors": [{"code": "dns_check_in_progress", "message": "A DNS check is already running"}]}
            return code, {"status": "incomplete"}
        if m2.group(2) == "status" and method == "GET":
            if d["checks"] > 0:
                d["reads"] += 1
            platform_save(state)
            done = d["checks"] > 0 and d["reads"] > flags.get("complete_after_reads", 1)
            st = "complete" if done else "in_process"
            cnames = {t["host"].split(".")[0]: {"record_type": t["record_type"], "from": t["host"], "to": t["value"],
                                                 "verified": done, "required": t["required"]} for t in d["dns_targets"]}
            return 200, {"dns": {"status": "complete" if done else "not_started", "cnames": cnames},
                         "ssl": {"status": st, "required": True},
                         "ssl_hosts": {"clerk." + d["name"]: {"status": st}, "accounts." + d["name"]: {"status": st}},
                         "mail": {"status": flags.get("mail_status", "complete"), "required": True},
                         "status": "complete" if done else "incomplete"}
    return err404


class Clerk(Base):
    service = "clerk"

    def route(self, method):
        parts = urlsplit(self.path)
        path = parts.path
        if path.startswith("/v1/platform/"):
            b = self.body()
            log_call({"service": "clerk-platform", "method": method, "path": path, "query": parts.query, "body": b})
            if not self.authorized():
                return None
            with LOCK:
                status, payload = platform_route(method, path, parse_qs(parts.query), b)
            return self.reply(status, payload)
        log_call({"service": "clerk", "method": method, "path": path})
        if not self.authorized():
            return None
        if method == "GET" and path == "/v1/domains":
            with LOCK:
                flags = platform_load("platform_flags.json", {})
                if flags.get("backend_503", 0) > 0:
                    flags["backend_503"] -= 1
                    with open(platform_file("platform_flags.json"), "w", encoding="utf-8") as f:
                        json.dump(flags, f)
                    return self.reply(503, {"errors": [{"code": "unavailable", "message": "try again"}]})
                url = backend_frontend_url(self.headers.get("Authorization", "")[len("Bearer "):])
            if url is None:
                return self.reply(401, {"errors": [{"code": "authentication_invalid", "message": "invalid secret key"}]})
            satellite = False
            if isinstance(url, dict):
                satellite = url.get("is_satellite", False)
                url = url["frontend_api_url"]
            host = url.split("://", 1)[1]
            return self.reply(200, {"data": [{"object": "domain", "id": "dmn_backend", "name": host.removeprefix("clerk."),
                                               "is_satellite": satellite, "frontend_api_url": url}], "total_count": 1})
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


# --------------------------------------------------------------------------- egress sink

class Egress(Base):
    """HTTP(S) proxy that refuses everything: set as HTTPS_PROXY/HTTP_PROXY, it records (and
    blocks) any attempt to reach a real service, e.g. api.godaddy.com or backboard.railway.app."""
    service = "egress"

    def refuse(self, method):
        target = self.path if method == "CONNECT" else (urlsplit(self.path).netloc or self.headers.get("Host", ""))
        log_call({"service": "egress", "method": method, "host": target.split(":")[0], "target": target})
        self.reply(403, {"message": "egress blocked by the dry run"})
        self.close_connection = True

    def do_CONNECT(self):
        self.refuse("CONNECT")

    def do_GET(self):
        self.refuse("GET")

    def do_POST(self):
        self.refuse("POST")

    def do_PUT(self):
        self.refuse("PUT")

    def do_PATCH(self):
        self.refuse("PATCH")

    def do_DELETE(self):
        self.refuse("DELETE")


# --------------------------------------------------------------------------- startup

def serve(state_dir, ready_file):
    global STATE_DIR
    STATE_DIR = state_dir
    os.makedirs(state_dir, exist_ok=True)
    open(os.path.join(state_dir, "calls.jsonl"), "a", encoding="utf-8").close()
    servers = {name: ThreadingHTTPServer(("127.0.0.1", 0), handler)
               for name, handler in (("railway", Railway), ("cloudflare", Cloudflare), ("clerk", Clerk), ("egress", Egress))}
    for s in servers.values():
        threading.Thread(target=s.serve_forever, daemon=True).start()
    port = {k: s.server_address[1] for k, s in servers.items()}
    urls = {
        "railway": f"http://127.0.0.1:{port['railway']}/graphql/v2",
        "cloudflare": f"http://127.0.0.1:{port['cloudflare']}/client/v4",
        "clerk": f"http://127.0.0.1:{port['clerk']}",
        "egress": f"http://127.0.0.1:{port['egress']}",
    }
    tmp = ready_file + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(urls, f)
    os.replace(tmp, ready_file)
    threading.Event().wait()


def main(argv):
    if len(argv) != 4 or argv[1] != "serve":
        print("usage: mock-apis.py serve <dir> <ready-file>", file=sys.stderr)
        return 64
    serve(argv[2], argv[3])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
