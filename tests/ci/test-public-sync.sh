#!/usr/bin/env bash
# Hermetic tests for tests/ci/verify-public-sync.sh: a local fake HTTP server (Python stdlib)
# mocks the GitHub API, GHCR registry, and Docker Hub API. No external network calls, no secrets.
#
# Covered cases: IN_SYNC, PR_OPEN (strict and allowed), DRIFT (no PR, stale PR), IMAGE_STALE
# (wrong commit, missing image, Docker Hub mismatch), NOT_BOOTSTRAPPED (allowed and required),
# technical error (exit code 2), and verifying the GitHub token is never sent to registries.
#
# Usage: tests/ci/test-public-sync.sh         (compatible with bash 3.2, macOS)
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

# --- Mock server: routes described by $WORK/scenario.json, re-read on each request. ---
cat >"$WORK/mock.py" <<'PY'
"""Mock GitHub / GHCR / Docker Hub for tests/ci/test-public-sync.sh.

serve <scenario.json> <ready-file> <requests.log> : serve routes from scenario.
scenario <scenario.json> <options…>              : write a scenario file.
"""
import argparse, hashlib, http.server, json, sys, urllib.parse

REPO = "gitfacet/gitfacet-server"
HUB_REPO = "gitfacet/gitfacet-server"
MAIN_SHA = "a" * 40
OTHER_SHA = "b" * 40
GH_TOKEN = "test-github-token"


def canonical(obj):
    return json.dumps(obj, sort_keys=True).encode("utf-8")


def build(args):
    routes = {}

    def put(path, status=200, body=b"", ctype="application/json", location=None):
        routes[path] = {"status": status, "body": body.decode("utf-8"), "ctype": ctype, "location": location}

    api = "/api/repos/" + REPO
    if args.fail_api:
        put(api, 500, b'{"message":"outage"}')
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
        # Multi-architecture index with an attestation entry (platform unknown) first.
        index = canonical({"schemaVersion": 2, "mediaType": "application/vnd.oci.image.index.v1+json",
                           "manifests": [
                               {"digest": "sha256:" + "e" * 64, "platform": {"os": "unknown", "architecture": "unknown"}},
                               {"digest": "sha256:" + "f" * 64, "platform": {"os": "linux", "architecture": "arm64"}},
                               {"digest": platform_digest, "platform": {"os": "linux", "architecture": "amd64"}},
                           ]})
        index_digest = "sha256:" + hashlib.sha256(index).hexdigest()
        reg = "/ghcr/v2/" + REPO
        put("/ghcr/token", 200, canonical({"token": "anonymous-token"}))
        put(reg + "/manifests/latest", 200, index, "application/vnd.oci.image.index.v1+json")
        put(reg + "/manifests/" + platform_digest, 200, platform, "application/vnd.oci.image.manifest.v1+json")
        # Like GHCR: config is served via redirect to another path.
        put(reg + "/blobs/" + config_digest, 307, b"", location="/storage/" + config_digest)
        put("/storage/" + config_digest, 200, config, "application/octet-stream")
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
            route = routes.get(self.path)  # ref (?ref=) is part of the route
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
[ -s "$WORK/ready" ] || { echo "mock server failed to start" >&2; exit 1; }
PORT="$(cat "$WORK/ready")"
BASE="http://127.0.0.1:${PORT}"

# Real export assembled once; its hash serves as "current OSS code".
"$ASSEMBLE" "$WORK/export" >/dev/null
TREE="$("$ASSEMBLE" --tree-hash "$WORK/export")"
OTHER_TREE="$(printf '0%.0s' $(seq 1 64))"
OTHER_SHA="$(printf 'b%.0s' $(seq 1 40))"
GH_TOKEN="test-github-token"

pass=0
# expect <name> <expected exit code> <expected status> <scenario options…> -- <verify options…>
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
  # bash 3.2: an empty array does not expand safely under `set -u`.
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
    echo "FAIL: $name — expected code $want_rc / $want_status, got code $rc / ${got_status:-no status}" >&2
    exit 1
  fi
  LAST_OUT="$out"
  pass=$((pass + 1))
  printf 'ok  %-58s code %s  %s\n' "$name" "$rc" "$got_status"
}

echo "=== verify-public-sync.sh against mock GitHub / GHCR / Docker Hub ($BASE) ==="

# --- NOT_BOOTSTRAPPED ---
expect "missing repo (allowed by default)" 0 NOT_BOOTSTRAPPED --no-repo --
printf '%s\n' "$LAST_OUT" | grep -q 'WARNING: NOT_BOOTSTRAPPED' || { echo "missing warning" >&2; exit 1; }
expect "missing repo, --require-bootstrapped" 1 NOT_BOOTSTRAPPED --no-repo -- --require-bootstrapped
expect "repo still private" 0 NOT_BOOTSTRAPPED --private --main-tree "$TREE" --

# --- IN_SYNC ---
expect "main and image up to date (strict)" 0 IN_SYNC --main-tree "$TREE" --image-tree "$TREE" -- --strict
expect "main and image up to date (default mode)" 0 IN_SYNC --main-tree "$TREE" --
expect "main and image up to date, --allow-pending-pr" 0 IN_SYNC --main-tree "$TREE" -- --allow-pending-pr
expect "up to date, stale PR still open" 0 IN_SYNC --main-tree "$TREE" --pr-tree "$OTHER_TREE" --
TEST_DOCKERHUB_REPO="" expect "up to date, Docker Hub not configured" 0 IN_SYNC --main-tree "$TREE" --no-hub-tag --
# Default path: without PUBLIC_EXPORT_DIR, the script assembles the export itself.
TEST_EXPORT_DIR="" expect "up to date, export assembled by script" 0 IN_SYNC --main-tree "$TREE" --

# --- PR_OPEN ---
expect "up-to-date PR pending (strict)" 1 PR_OPEN --main-tree "$OTHER_TREE" --pr-tree "$TREE" -- --strict
expect "up-to-date PR pending (default mode)" 1 PR_OPEN --main-tree "$OTHER_TREE" --pr-tree "$TREE" --
expect "up-to-date PR pending, --allow-pending-pr" 0 PR_OPEN --main-tree "$OTHER_TREE" --pr-tree "$TREE" -- --allow-pending-pr
printf '%s\n' "$LAST_OUT" | grep -q 'WARNING: PR_OPEN' || { echo "missing warning" >&2; exit 1; }
expect "first PR (main without manifest)" 0 PR_OPEN --pr-tree "$TREE" -- --allow-pending-pr

# --- DRIFT ---
expect "drift without PR" 1 DRIFT --main-tree "$OTHER_TREE" --
expect "drift without PR, --allow-pending-pr" 1 DRIFT --main-tree "$OTHER_TREE" -- --allow-pending-pr
expect "drift, open PR is stale" 1 DRIFT --main-tree "$OTHER_TREE" --pr-tree "$OTHER_TREE" -- --allow-pending-pr
expect "main without manifest, no PR" 1 DRIFT --

# --- IMAGE_STALE ---
expect "image from another commit" 1 IMAGE_STALE --main-tree "$TREE" --image-revision "$OTHER_SHA" --
expect "image from another commit, --allow-pending-pr" 1 IMAGE_STALE --main-tree "$TREE" --image-revision "$OTHER_SHA" -- --allow-pending-pr
expect "image missing or not public" 1 IMAGE_STALE --main-tree "$TREE" --no-image --
expect "image tree label mismatch" 1 IMAGE_STALE --main-tree "$TREE" --image-tree "$OTHER_TREE" --
expect "Docker Hub: different digest" 1 IMAGE_STALE --main-tree "$TREE" --hub-digest "sha256:$OTHER_TREE" --
expect "Docker Hub: missing tag" 1 IMAGE_STALE --main-tree "$TREE" --no-hub-tag --

# --- Technical error: neither green nor drift, exit code 2. ---
expect "GitHub API outage" 2 ERROR --fail-api --
rc=0
bash "$VERIFY" --strict --allow-pending-pr >/dev/null 2>&1 || rc=$?
[ "$rc" = 2 ] || { echo "FAIL: --strict and --allow-pending-pr together should return 2 (got $rc)" >&2; exit 1; }
rc=0
bash "$VERIFY" --unknown >/dev/null 2>&1 || rc=$?
[ "$rc" = 2 ] || { echo "FAIL: unknown option should return 2 (got $rc)" >&2; exit 1; }

# --- Report is written for GitHub Actions. ---
for state in IN_SYNC PR_OPEN DRIFT IMAGE_STALE NOT_BOOTSTRAPPED; do
  grep -q "Public repository sync: .${state}." "$WORK/summary.md" || { echo "FAIL: summary $state missing" >&2; exit 1; }
done

# --- GitHub token goes only to GitHub API, never to a registry or storage. ---
python3 - "$WORK/requests.log" "$GH_TOKEN" <<'PY'
import json, sys

log, token = sys.argv[1], sys.argv[2]
api = leaked = registry = 0
for line in open(log, encoding="utf-8"):
    r = json.loads(line)
    auth = r["authorization"] or ""
    if r["path"].startswith("/api/"):
        api += 1
        assert auth == f"Bearer {token}", f"token missing from GitHub API call: {r['path']}"
    else:
        registry += 1
        if token in auth:
            leaked += 1
        if r["path"].startswith("/storage/"):
            assert not auth, f"Authorization header forwarded on redirect: {r['path']}"
assert api > 0 and registry > 0, "mock server log incomplete"
assert leaked == 0, f"GitHub token sent {leaked} times outside GitHub API"
print(f"ok  GitHub token: {api} API calls, 0 leaks across {registry} registry calls")
PY

echo "test-public-sync: OK ($pass cases)"
