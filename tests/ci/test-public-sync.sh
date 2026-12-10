#!/usr/bin/env bash
# Essais hermétiques de tests/ci/verify-public-sync.sh : un faux serveur HTTP local (Python,
# stdlib) joue l'API GitHub, le registre GHCR et l'API Docker Hub. Aucun appel réseau extérieur,
# aucun secret.
#
# Cas prouvés : IN_SYNC, PR_OPEN (strict et toléré), DRIFT (sans PR, PR périmée), IMAGE_STALE
# (mauvais commit, image absente, Docker Hub différent), NOT_BOOTSTRAPPED (toléré et exigé),
# erreur technique (code 2), et le jeton GitHub n'est jamais envoyé aux registres.
#
# Usage : tests/ci/test-public-sync.sh        (compatible bash 3.2, macOS)
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
VERIFY="$HERE/verify-public-sync.sh"
ASSEMBLE="$REPO_ROOT/dist/assemble-public.sh"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/gitfacet-test-public-sync.XXXXXX")"
MOCK_PID=""
cleanup() {
  if [ -n "$MOCK_PID" ]; then
    kill "$MOCK_PID" 2>/dev/null || true
    wait "$MOCK_PID" 2>/dev/null || true
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

# --- Faux serveur : routes décrites par $WORK/scenario.json, relu à chaque requête. ---
cat >"$WORK/mock.py" <<'PY'
"""Faux GitHub / GHCR / Docker Hub pour tests/ci/test-public-sync.sh.

serve <scenario.json> <ready-file> <requests.log> : sert les routes du scénario.
scenario <scenario.json> <options…>              : écrit un scénario.
"""
import argparse, hashlib, http.server, json, sys, urllib.parse

REPO = "gitfacet/gitfacet-server"
HUB_REPO = "gitfacet/gitfacet-server"
MAIN_SHA = "a" * 40
OTHER_SHA = "b" * 40
GH_TOKEN = "jeton-github-de-test"


def canonical(obj):
    return json.dumps(obj, sort_keys=True).encode("utf-8")


def build(args):
    routes = {}

    def put(path, status=200, body=b"", ctype="application/json", location=None):
        routes[path] = {"status": status, "body": body.decode("utf-8"), "ctype": ctype, "location": location}

    api = "/api/repos/" + REPO
    if args.fail_api:
        put(api, 500, b'{"message":"panne"}')
        return routes
    if args.no_repo:
        put(api, 404, b'{"message":"Not Found"}')
        return routes
    put(api, 200, canonical({"full_name": REPO, "private": bool(args.private), "default_branch": "main"}))
    put(api + "/commits/main", 200, canonical({"sha": MAIN_SHA}))
    if args.main_tree:
        put(api + "/contents/PUBLIC_MANIFEST.json?ref=main", 200,
            canonical({"schema_version": 1, "repository": REPO, "source_commit": "c" * 40,
                       "oss_tree_sha256": args.main_tree, "versions": {}}))
    pulls = []
    if args.pr_tree:
        pulls = [{"number": 7, "html_url": "https://github.com/" + REPO + "/pull/7",
                  "head": {"ref": "sync/oss-main"}, "base": {"ref": "main"}}]
        put(api + "/contents/PUBLIC_MANIFEST.json?ref=sync%2Foss-main", 200,
            canonical({"schema_version": 1, "repository": REPO, "source_commit": "d" * 40,
                       "oss_tree_sha256": args.pr_tree, "versions": {}}))
    put(api + "/pulls", 200, canonical(pulls))

    if not args.no_image:
        labels = {"org.opencontainers.image.revision": args.image_revision or MAIN_SHA,
                  "org.opencontainers.image.source": "https://github.com/" + REPO}
        if args.image_tree:
            labels["io.gitfacet.oss-tree-sha256"] = args.image_tree
        config = canonical({"architecture": "amd64", "os": "linux", "config": {"Labels": labels, "User": "2001:2001"}})
        config_digest = "sha256:" + hashlib.sha256(config).hexdigest()
        platform = canonical({"schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
                              "config": {"mediaType": "application/vnd.oci.image.config.v1+json",
                                         "digest": config_digest, "size": len(config)}, "layers": []})
        platform_digest = "sha256:" + hashlib.sha256(platform).hexdigest()
        # Index multi-architecture, avec une entrée d'attestation (plateforme unknown) en tête.
        index = canonical({"schemaVersion": 2, "mediaType": "application/vnd.oci.image.index.v1+json",
                           "manifests": [
                               {"digest": "sha256:" + "e" * 64, "platform": {"os": "unknown", "architecture": "unknown"}},
                               {"digest": "sha256:" + "f" * 64, "platform": {"os": "linux", "architecture": "arm64"}},
                               {"digest": platform_digest, "platform": {"os": "linux", "architecture": "amd64"}},
                           ]})
        index_digest = "sha256:" + hashlib.sha256(index).hexdigest()
        reg = "/ghcr/v2/" + REPO
        put("/ghcr/token", 200, canonical({"token": "jeton-anonyme"}))
        put(reg + "/manifests/latest", 200, index, "application/vnd.oci.image.index.v1+json")
        put(reg + "/manifests/" + platform_digest, 200, platform, "application/vnd.oci.image.manifest.v1+json")
        # Comme GHCR : la configuration est servie par redirection vers un autre chemin.
        put(reg + "/blobs/" + config_digest, 307, b"", location="/stockage/" + config_digest)
        put("/stockage/" + config_digest, 200, config, "application/octet-stream")
        if not args.no_hub_tag:
            put("/hub/v2/repositories/" + HUB_REPO + "/tags/latest", 200,
                canonical({"name": "latest", "digest": args.hub_digest or index_digest}))
    else:
        put("/ghcr/token", 401, b'{"errors":[{"code":"DENIED"}]}')
    return routes


class Handler(http.server.BaseHTTPRequestHandler):
    scenario = None
    log_path = None

    def log_message(self, *_args):
        pass

    def do_GET(self):
        with open(self.scenario, encoding="utf-8") as f:
            routes = json.load(f)
        parsed = urllib.parse.urlsplit(self.path)
        with open(self.log_path, "a", encoding="utf-8") as f:
            f.write(json.dumps({"path": self.path, "authorization": self.headers.get("Authorization")}) + "\n")
        route = routes.get(self.path) or routes.get(parsed.path)
        if "/contents/" in parsed.path:
            route = routes.get(self.path)  # la référence (?ref=) fait partie de la route
        if route is None:
            route = {"status": 404, "body": '{"message":"Not Found"}', "ctype": "application/json", "location": None}
        body = route["body"].encode("utf-8")
        self.send_response(route["status"])
        self.send_header("Content-Type", route["ctype"])
        self.send_header("Content-Length", str(len(body)))
        if route.get("location"):
            self.send_header("Location", route["location"])
        self.end_headers()
        self.wfile.write(body)


def main():
    if sys.argv[1] == "serve":
        Handler.scenario, ready, Handler.log_path = sys.argv[2], sys.argv[3], sys.argv[4]
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        with open(ready, "w", encoding="utf-8") as f:
            f.write(str(server.server_address[1]))
        server.serve_forever()
    parser = argparse.ArgumentParser()
    parser.add_argument("out")
    for flag in ("--no-repo", "--private", "--fail-api", "--no-image", "--no-hub-tag"):
        parser.add_argument(flag, action="store_true")
    for opt in ("--main-tree", "--pr-tree", "--image-revision", "--image-tree", "--hub-digest"):
        parser.add_argument(opt, default="")
    args = parser.parse_args(sys.argv[2:])
    with open(args.out, "w", encoding="utf-8") as f:
        json.dump(build(args), f)


if __name__ == "__main__":
    main()
PY
python3 -m py_compile "$WORK/mock.py"

echo '{}' >"$WORK/scenario.json"
: >"$WORK/requests.log"
python3 "$WORK/mock.py" serve "$WORK/scenario.json" "$WORK/ready" "$WORK/requests.log" &
MOCK_PID=$!
for _ in $(seq 1 50); do
  [ -s "$WORK/ready" ] && break
  sleep 0.1
done
[ -s "$WORK/ready" ] || { echo "faux serveur non démarré" >&2; exit 1; }
PORT="$(cat "$WORK/ready")"
BASE="http://127.0.0.1:${PORT}"

# Export réel, assemblé une fois ; son empreinte sert de « code libre courant ».
"$ASSEMBLE" "$WORK/export" >/dev/null
TREE="$("$ASSEMBLE" --tree-hash "$WORK/export")"
OTHER_TREE="$(printf '0%.0s' $(seq 1 64))"
OTHER_SHA="$(printf 'b%.0s' $(seq 1 40))"
GH_TOKEN="jeton-github-de-test"

pass=0
# expect <nom> <code attendu> <état attendu> <options du scénario…> -- <options de verify…>
expect() {
  local name="$1" want_rc="$2" want_status="$3"
  shift 3
  local scenario=() flags=() seen_sep=0 a
  for a in "$@"; do
    if [ "$a" = "--" ]; then
      seen_sep=1
    elif [ "$seen_sep" -eq 0 ]; then
      scenario+=("$a")
    else
      flags+=("$a")
    fi
  done
  # bash 3.2 : un tableau vide ne se développe pas sous `set -u`.
  python3 "$WORK/mock.py" scenario "$WORK/scenario.json" ${scenario[@]+"${scenario[@]}"}
  local rc=0 out
  out=$(
    PUBLIC_REPO=gitfacet/gitfacet-server \
    GITHUB_API_URL="$BASE/api" \
    GHCR_REGISTRY_URL="$BASE/ghcr" \
    DOCKERHUB_API_URL="$BASE/hub" \
    DOCKERHUB_REPO="${TEST_DOCKERHUB_REPO-gitfacet/gitfacet-server}" \
    PUBLIC_API_TOKEN="$GH_TOKEN" \
    PUBLIC_EXPORT_DIR="${TEST_EXPORT_DIR-$WORK/export}" \
    GITHUB_STEP_SUMMARY="$WORK/summary.md" \
    GITHUB_ACTIONS=false \
      bash "$VERIFY" ${flags[@]+"${flags[@]}"} 2>&1
  ) || rc=$?
  local got_status
  got_status=$(printf '%s\n' "$out" | sed -n 's/^PUBLIC_SYNC_STATUS=//p' | tail -1)
  if [ "$rc" != "$want_rc" ] || [ "$got_status" != "$want_status" ]; then
    printf '%s\n' "$out" >&2
    echo "ÉCHEC : $name — attendu code $want_rc / $want_status, obtenu code $rc / ${got_status:-aucun état}" >&2
    exit 1
  fi
  LAST_OUT="$out"
  pass=$((pass + 1))
  printf 'ok  %-58s code %s  %s\n' "$name" "$rc" "$got_status"
}

echo "=== verify-public-sync.sh contre un faux GitHub / GHCR / Docker Hub ($BASE) ==="

# --- NOT_BOOTSTRAPPED ---
expect "dépôt absent (toléré par défaut)" 0 NOT_BOOTSTRAPPED --no-repo --
printf '%s\n' "$LAST_OUT" | grep -q 'AVERTISSEMENT : NOT_BOOTSTRAPPED' || { echo "avertissement absent" >&2; exit 1; }
expect "dépôt absent, --require-bootstrapped" 1 NOT_BOOTSTRAPPED --no-repo -- --require-bootstrapped
expect "dépôt encore privé" 0 NOT_BOOTSTRAPPED --private --main-tree "$TREE" --

# --- IN_SYNC ---
expect "main et image à jour (strict)" 0 IN_SYNC --main-tree "$TREE" --image-tree "$TREE" -- --strict
expect "main et image à jour (mode par défaut)" 0 IN_SYNC --main-tree "$TREE" --
expect "main et image à jour, --allow-pending-pr" 0 IN_SYNC --main-tree "$TREE" -- --allow-pending-pr
expect "à jour, PR périmée encore ouverte" 0 IN_SYNC --main-tree "$TREE" --pr-tree "$OTHER_TREE" --
TEST_DOCKERHUB_REPO="" expect "à jour, Docker Hub non configuré" 0 IN_SYNC --main-tree "$TREE" --no-hub-tag --
# Chemin par défaut : sans PUBLIC_EXPORT_DIR, le script assemble lui-même l'export.
TEST_EXPORT_DIR="" expect "à jour, export assemblé par le script" 0 IN_SYNC --main-tree "$TREE" --

# --- PR_OPEN ---
expect "PR à jour en attente (strict)" 1 PR_OPEN --main-tree "$OTHER_TREE" --pr-tree "$TREE" -- --strict
expect "PR à jour en attente (mode par défaut)" 1 PR_OPEN --main-tree "$OTHER_TREE" --pr-tree "$TREE" --
expect "PR à jour en attente, --allow-pending-pr" 0 PR_OPEN --main-tree "$OTHER_TREE" --pr-tree "$TREE" -- --allow-pending-pr
printf '%s\n' "$LAST_OUT" | grep -q 'AVERTISSEMENT : PR_OPEN' || { echo "avertissement absent" >&2; exit 1; }
expect "première PR (main sans manifeste)" 0 PR_OPEN --pr-tree "$TREE" -- --allow-pending-pr

# --- DRIFT ---
expect "écart sans PR" 1 DRIFT --main-tree "$OTHER_TREE" --
expect "écart sans PR, --allow-pending-pr" 1 DRIFT --main-tree "$OTHER_TREE" -- --allow-pending-pr
expect "écart, PR ouverte mais périmée" 1 DRIFT --main-tree "$OTHER_TREE" --pr-tree "$OTHER_TREE" -- --allow-pending-pr
expect "main sans manifeste, aucune PR" 1 DRIFT --

# --- IMAGE_STALE ---
expect "image d'un autre commit" 1 IMAGE_STALE --main-tree "$TREE" --image-revision "$OTHER_SHA" --
expect "image d'un autre commit, --allow-pending-pr" 1 IMAGE_STALE --main-tree "$TREE" --image-revision "$OTHER_SHA" -- --allow-pending-pr
expect "image absente ou non publique" 1 IMAGE_STALE --main-tree "$TREE" --no-image --
expect "libellé d'arbre de l'image différent" 1 IMAGE_STALE --main-tree "$TREE" --image-tree "$OTHER_TREE" --
expect "Docker Hub : autre empreinte" 1 IMAGE_STALE --main-tree "$TREE" --hub-digest "sha256:$OTHER_TREE" --
expect "Docker Hub : étiquette absente" 1 IMAGE_STALE --main-tree "$TREE" --no-hub-tag --

# --- Erreur technique : ni vert ni « écart », code 2. ---
expect "API GitHub en panne" 2 ERROR --fail-api --
rc=0
bash "$VERIFY" --strict --allow-pending-pr >/dev/null 2>&1 || rc=$?
[ "$rc" = 2 ] || { echo "ÉCHEC : --strict et --allow-pending-pr ensemble devraient rendre 2 (obtenu $rc)" >&2; exit 1; }
rc=0
bash "$VERIFY" --inconnu >/dev/null 2>&1 || rc=$?
[ "$rc" = 2 ] || { echo "ÉCHEC : option inconnue devrait rendre 2 (obtenu $rc)" >&2; exit 1; }

# --- Le rapport est écrit pour GitHub Actions. ---
for state in IN_SYNC PR_OPEN DRIFT IMAGE_STALE NOT_BOOTSTRAPPED; do
  grep -q "Synchronisation du dépôt public : .${state}." "$WORK/summary.md" || { echo "ÉCHEC : résumé $state absent" >&2; exit 1; }
done

# --- Le jeton GitHub part vers l'API GitHub seulement, jamais vers un registre ni un stockage. ---
python3 - "$WORK/requests.log" "$GH_TOKEN" <<'PY'
import json, sys

log, token = sys.argv[1], sys.argv[2]
api = leaked = registry = 0
for line in open(log, encoding="utf-8"):
    r = json.loads(line)
    auth = r["authorization"] or ""
    if r["path"].startswith("/api/"):
        api += 1
        assert auth == f"Bearer {token}", f"jeton absent d'un appel à l'API GitHub : {r['path']}"
    else:
        registry += 1
        if token in auth:
            leaked += 1
        if r["path"].startswith("/stockage/"):
            assert not auth, f"en-tête d'identification suivi dans une redirection : {r['path']}"
assert api > 0 and registry > 0, "journal du faux serveur incomplet"
assert leaked == 0, f"jeton GitHub envoyé {leaked} fois hors de l'API GitHub"
print(f"ok  jeton GitHub : {api} appels à l'API, 0 fuite sur {registry} appels aux registres")
PY

echo "test-public-sync: OK ($pass cas)"
