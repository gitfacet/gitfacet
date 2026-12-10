#!/usr/bin/env bash
# Do the public repository gitfacet/gitfacet-server and its published image match the open-source
# code in this repository? Compares the current export (dist/assemble-public.sh, `oss_tree_sha256`
# hash) with:
#   - PUBLIC_MANIFEST.json on `main` of the public repo (GitHub API);
#   - the open sync PR from branch `sync/oss-main`, if one exists;
#   - the `latest` image on GHCR (`org.opencontainers.image.revision` label, read anonymously),
#     and on Docker Hub if DOCKERHUB_REPO is set.
#
# Usage: tests/ci/verify-public-sync.sh [--strict | --allow-pending-pr] [--require-bootstrapped]
#
# States (last line of output: PUBLIC_SYNC_STATUS=<state>) and exit codes:
#   IN_SYNC           0   public main and published image match current open-source code
#   PR_OPEN           1   an up-to-date sync PR is awaiting human merge
#                         (0 with --allow-pending-pr, with a warning)
#   DRIFT             1   public main differs from open-source code, with no up-to-date sync PR
#   IMAGE_STALE       1   public main is up to date, but the published image does not come from its
#                         latest commit (or is not public)
#   NOT_BOOTSTRAPPED  0   public repository does not exist yet (1 with --require-bootstrapped)
#   (error)           2   usage, network, or unexpected response: unable to determine state
# --strict is the default mode.
#
# Variables (all optional, injectable for hermetic tests):
#   PUBLIC_REPO         public repository                  (default gitfacet/gitfacet-server)
#   GITHUB_API_URL      GitHub API                         (default https://api.github.com)
#   GHCR_REGISTRY_URL   image registry                     (default https://ghcr.io)
#   GHCR_IMAGE          image name in registry             (default PUBLIC_REPO)
#   IMAGE_TAG           checked tag                        (default latest)
#   DOCKERHUB_REPO      Docker Hub repo (account/repo); empty: skip Docker Hub check
#   DOCKERHUB_API_URL   Docker Hub API                     (default https://hub.docker.com)
#   SYNC_BRANCH         sync PR branch                     (default sync/oss-main)
#   PUBLIC_API_TOKEN    read-only GitHub token to avoid anonymous rate limits;
#                       sent only to GITHUB_API_URL, never to registries
#   PUBLIC_EXPORT_DIR   pre-assembled export to use (otherwise assembled in a temp directory)
#   GITHUB_STEP_SUMMARY if set (GitHub Actions), report is appended there
#
# Tools: python3 (stdlib), plus those required by dist/assemble-public.sh. Compatible with bash 3.2 (macOS).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
ASSEMBLE="$REPO_ROOT/dist/assemble-public.sh"

usage() {
  echo "usage: $0 [--strict | --allow-pending-pr] [--require-bootstrapped]" >&2
  exit 2
}

mode=""
require_bootstrapped=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --strict)
      [ -z "$mode" ] || usage
      mode=strict
      ;;
    --allow-pending-pr)
      [ -z "$mode" ] || usage
      mode=allow-pending-pr
      ;;
    --require-bootstrapped) require_bootstrapped=1 ;;
    *) usage ;;
  esac
  shift
done
mode="${mode:-strict}"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/gitfacet-public-sync.XXXXXX")"
cleanup() {
  rm -rf "$WORK"
}
trap cleanup EXIT

export_dir="${PUBLIC_EXPORT_DIR:-}"
if [ -z "$export_dir" ]; then
  export_dir="$WORK/export"
  "$ASSEMBLE" "$export_dir" >/dev/null
fi
if [ ! -f "$export_dir/PUBLIC_MANIFEST.json" ]; then
  echo "verify-public-sync: PUBLIC_MANIFEST.json missing from $export_dir" >&2
  exit 2
fi
local_tree="$("$ASSEMBLE" --tree-hash "$export_dir")"

public_repo="${PUBLIC_REPO:-gitfacet/gitfacet-server}"

PUBLIC_REPO="$public_repo" \
GITHUB_API_URL="${GITHUB_API_URL:-https://api.github.com}" \
GHCR_REGISTRY_URL="${GHCR_REGISTRY_URL:-https://ghcr.io}" \
GHCR_IMAGE="${GHCR_IMAGE:-$public_repo}" \
IMAGE_TAG="${IMAGE_TAG:-latest}" \
DOCKERHUB_REPO="${DOCKERHUB_REPO:-}" \
DOCKERHUB_API_URL="${DOCKERHUB_API_URL:-https://hub.docker.com}" \
SYNC_BRANCH="${SYNC_BRANCH:-sync/oss-main}" \
PUBLIC_API_TOKEN="${PUBLIC_API_TOKEN:-}" \
SYNC_MODE="$mode" \
SYNC_REQUIRE_BOOTSTRAPPED="$require_bootstrapped" \
SYNC_EXPORT_DIR="$export_dir" \
SYNC_LOCAL_TREE="$local_tree" \
  python3 - <<'PY'
import hashlib, json, os, re, sys, urllib.error, urllib.parse, urllib.request

env = os.environ
REPO = env["PUBLIC_REPO"]
API = env["GITHUB_API_URL"].rstrip("/")
REGISTRY = env["GHCR_REGISTRY_URL"].rstrip("/")
IMAGE = env["GHCR_IMAGE"].lower()
TAG = env["IMAGE_TAG"]
HUB_REPO = env["DOCKERHUB_REPO"]
HUB_API = env["DOCKERHUB_API_URL"].rstrip("/")
BRANCH = env["SYNC_BRANCH"]
TOKEN = env["PUBLIC_API_TOKEN"]
MODE = env["SYNC_MODE"]
REQUIRE_BOOTSTRAPPED = env["SYNC_REQUIRE_BOOTSTRAPPED"] == "1"
LOCAL_TREE = env["SYNC_LOCAL_TREE"]

HEX64 = re.compile(r"^[0-9a-f]{64}$")
report = []  # (label, value) rows


class Unknown(Exception):
    """Unable to conclude (network error, unexpected response)."""


def note(label, value):
    report.append((label, value))


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def fetch(url, headers=None, ok=(200,), missing=(404,)):
    """Return (status, body, headers). Redirects are followed WITHOUT Authorization headers
    (like curl): a token is never sent to any host other than the intended target."""
    headers = dict(headers or {})
    headers.setdefault("User-Agent", "gitfacet-public-sync-check")
    for _ in range(5):
        if not url.startswith(("https://", "http://127.0.0.1:", "http://localhost:")):
            raise Unknown(f"rejected URL (https required): {url}")
        req = urllib.request.Request(url, headers=headers)
        try:
            with OPENER.open(req, timeout=30) as resp:
                return resp.status, resp.read(), resp.headers
        except urllib.error.HTTPError as e:
            if e.code in (301, 302, 303, 307, 308) and e.headers.get("Location"):
                url = urllib.parse.urljoin(url, e.headers["Location"])
                headers.pop("Authorization", None)
                continue
            if e.code in missing:
                return e.code, e.read(), e.headers
            raise Unknown(f"{url}: HTTP {e.code}")
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            raise Unknown(f"{url}: {e}")
    raise Unknown(f"{url}: too many redirects")


def github(path, accept="application/vnd.github+json", missing=(404,)):
    headers = {"Accept": accept, "X-GitHub-Api-Version": "2022-11-28"}
    if TOKEN:
        headers["Authorization"] = f"Bearer {TOKEN}"
    return fetch(f"{API}{path}", headers, missing=missing)


def parse_json(body, what):
    try:
        return json.loads(body.decode("utf-8"))
    except (ValueError, UnicodeDecodeError):
        raise Unknown(f"{what}: expected JSON")


def manifest_tree(ref):
    """oss_tree_sha256 from PUBLIC_MANIFEST.json in the public repo at the given ref, or None."""
    q = urllib.parse.quote(ref, safe="")
    code, body, _ = github(f"/repos/{REPO}/contents/PUBLIC_MANIFEST.json?ref={q}",
                           accept="application/vnd.github.raw+json")
    if code != 200:
        return None, None
    m = parse_json(body, f"PUBLIC_MANIFEST.json ({ref})")
    tree = m.get("oss_tree_sha256") if isinstance(m, dict) else None
    if not isinstance(tree, str) or not HEX64.match(tree):
        return None, None
    return tree, m.get("source_commit")


def image_state(main_sha, main_tree):
    """Return None if the published image comes from the latest commit on main, otherwise a reason."""
    scope = urllib.parse.quote(f"repository:{IMAGE}:pull", safe="")
    code, body, _ = fetch(f"{REGISTRY}/token?service=ghcr.io&scope={scope}", missing=(401, 403, 404))
    if code != 200:
        return f"image {IMAGE} missing or not public (anonymous token denied, HTTP {code})"
    token = parse_json(body, "registry token").get("token")
    if not token:
        return "registry did not return an anonymous token"
    auth = {"Authorization": f"Bearer {token}"}
    accept = ", ".join([
        "application/vnd.oci.image.index.v1+json",
        "application/vnd.docker.distribution.manifest.list.v2+json",
        "application/vnd.oci.image.manifest.v1+json",
        "application/vnd.docker.distribution.manifest.v2+json",
    ])

    def manifest(ref):
        return fetch(f"{REGISTRY}/v2/{IMAGE}/manifests/{ref}", dict(auth, Accept=accept),
                     missing=(401, 403, 404))

    code, body, _ = manifest(TAG)
    if code != 200:
        return f"image {IMAGE}:{TAG} missing or not public (HTTP {code})"
    digest = "sha256:" + hashlib.sha256(body).hexdigest()
    note("GHCR image", f"{IMAGE}:{TAG} @ {digest}")
    doc = parse_json(body, "image manifest")
    if "manifests" in doc:
        entries = [e for e in doc["manifests"]
                   if (e.get("platform") or {}).get("os") not in (None, "unknown")]
        chosen = next((e for e in entries if e["platform"].get("architecture") == "amd64"), None)
        chosen = chosen or (entries[0] if entries else None)
        if not chosen:
            return "image index has no platform manifest"
        code, body, _ = manifest(chosen["digest"])
        if code != 200:
            return f"platform manifest not found (HTTP {code})"
        doc = parse_json(body, "platform manifest")
    config_digest = (doc.get("config") or {}).get("digest")
    if not config_digest:
        return "image manifest has no config"
    code, body, _ = fetch(f"{REGISTRY}/v2/{IMAGE}/blobs/{config_digest}", auth, missing=(401, 403, 404))
    if code != 200:
        return f"image config not found (HTTP {code})"
    labels = (parse_json(body, "image config").get("config") or {}).get("Labels") or {}
    revision = labels.get("org.opencontainers.image.revision")
    note("Image commit", revision or "label missing")
    if revision != main_sha:
        return f"image built from {revision or 'unknown commit'}, public main is at {main_sha}"
    tree_label = labels.get("io.gitfacet.oss-tree-sha256")
    if tree_label is not None and tree_label != main_tree:
        return f"image label io.gitfacet.oss-tree-sha256 ({tree_label}) differs from public main"

    if HUB_REPO:
        tag = urllib.parse.quote(TAG, safe="")
        code, body, _ = fetch(f"{HUB_API}/v2/repositories/{HUB_REPO}/tags/{tag}")
        if code != 200:
            return f"Docker Hub: {HUB_REPO}:{TAG} missing (HTTP {code})"
        hub_digest = parse_json(body, "Docker Hub tag").get("digest")
        note("Docker Hub image", f"{HUB_REPO}:{TAG} @ {hub_digest}")
        if hub_digest != digest:
            return f"Docker Hub: {HUB_REPO}:{TAG} ({hub_digest}) differs from GHCR ({digest})"
    else:
        note("Docker Hub image", "not checked (DOCKERHUB_REPO empty)")
    return None


def evaluate():
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", REPO):
        raise Unknown(f"invalid PUBLIC_REPO: {REPO}")
    if HUB_REPO and not re.fullmatch(r"[a-z0-9._-]+/[a-z0-9._-]+", HUB_REPO):
        raise Unknown(f"invalid DOCKERHUB_REPO: {HUB_REPO}")
    if not HEX64.match(LOCAL_TREE):
        raise Unknown("invalid local hash")
    with open(os.path.join(env["SYNC_EXPORT_DIR"], "PUBLIC_MANIFEST.json"), encoding="utf-8") as f:
        local = json.load(f)
    if local.get("oss_tree_sha256") != LOCAL_TREE:
        raise Unknown("local PUBLIC_MANIFEST.json does not match exported tree")
    note("Public repo", REPO)
    note("Current OSS code", f"{LOCAL_TREE} (commit {local.get('source_commit')})")

    code, body, _ = github(f"/repos/{REPO}")
    if code == 404:
        return "NOT_BOOTSTRAPPED", f"repository {REPO} does not exist (or is not public)"
    if parse_json(body, "public repository").get("private"):
        return "NOT_BOOTSTRAPPED", f"repository {REPO} exists but is not yet public"

    # 409: empty repository (no commits).
    code, body, _ = github(f"/repos/{REPO}/commits/main", missing=(404, 409, 422))
    main_sha = parse_json(body, "main commit").get("sha") if code == 200 else None
    main_tree, main_source = (None, None)
    if main_sha:
        main_tree, main_source = manifest_tree("main")
    note("Public main", f"{main_tree or 'PUBLIC_MANIFEST.json missing'} (commit {main_sha or 'none'})")

    if main_tree == LOCAL_TREE:
        reason = image_state(main_sha, main_tree)
        if reason:
            return "IMAGE_STALE", reason
        return "IN_SYNC", "public main and published image match current open-source code"

    owner = REPO.split("/")[0]
    head = urllib.parse.quote(f"{owner}:{BRANCH}", safe="")
    code, body, _ = github(f"/repos/{REPO}/pulls?state=open&base=main&head={head}&per_page=20")
    pulls = parse_json(body, "PR list")
    if not isinstance(pulls, list):
        raise Unknown("PR list: expected array")
    pulls = [p for p in pulls if ((p.get("head") or {}).get("ref") == BRANCH)]
    if pulls:
        pr = pulls[0]
        pr_tree, _ = manifest_tree(BRANCH)
        note("Sync PR", f"#{pr.get('number')} {pr.get('html_url')} ({pr_tree or 'no manifest'})")
        if pr_tree == LOCAL_TREE:
            return "PR_OPEN", f"PR #{pr.get('number')} carries current open-source code and awaits human merge"
        return "DRIFT", f"PR #{pr.get('number')} is open but does not carry current open-source code"
    note("Sync PR", "no open PR")
    return "DRIFT", "public main differs from current open-source code and no sync PR is open"


try:
    status, detail = evaluate()
except Unknown as e:
    status, detail = "ERROR", str(e)

if status == "IN_SYNC":
    rc = 0
elif status == "PR_OPEN":
    rc = 0 if MODE == "allow-pending-pr" else 1
elif status == "NOT_BOOTSTRAPPED":
    rc = 1 if REQUIRE_BOOTSTRAPPED else 0
elif status == "ERROR":
    rc = 2
else:
    rc = 1

width = max((len(l) for l, _ in report), default=0)
print("=== Public repository sync ===")
for label, value in report:
    print(f"{label.ljust(width)} : {value}")
print(f"{'Status'.ljust(width)} : {status} — {detail}")
if rc == 0 and status in ("PR_OPEN", "NOT_BOOTSTRAPPED"):
    print(f"WARNING: {status} allowed ({detail})")
    if env.get("GITHUB_ACTIONS") == "true":
        print(f"::warning title=Public repo {status}::{detail}")
elif rc != 0 and env.get("GITHUB_ACTIONS") == "true":
    print(f"::error title=Public repo {status}::{detail}")

summary = env.get("GITHUB_STEP_SUMMARY")
if summary:
    with open(summary, "a", encoding="utf-8") as f:
        f.write(f"### Public repository sync: `{status}`\n\n{detail}\n\n| | |\n|---|---|\n")
        for label, value in report:
            f.write(f"| {label} | {value} |\n")
        f.write(f"| Mode | {MODE}{' + require-bootstrapped' if REQUIRE_BOOTSTRAPPED else ''} |\n\n")

print(f"PUBLIC_SYNC_STATUS={status}")
sys.exit(rc)
PY
