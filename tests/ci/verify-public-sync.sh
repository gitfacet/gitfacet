#!/usr/bin/env bash
# Le dépôt public gitfacet/gitfacet-server et l'image publiée suivent-ils le code libre de ce
# dépôt ? Compare l'export courant (dist/assemble-public.sh, empreinte `oss_tree_sha256`) avec :
#   - PUBLIC_MANIFEST.json sur `main` du dépôt public (API GitHub) ;
#   - la PR de synchronisation ouverte depuis la branche `sync/oss-main`, s'il y en a une ;
#   - l'image `latest` de GHCR (libellé `org.opencontainers.image.revision`, lu sans
#     s'identifier), et celle de Docker Hub si DOCKERHUB_REPO est défini.
#
# Usage : tests/ci/verify-public-sync.sh [--strict | --allow-pending-pr] [--require-bootstrapped]
#
# États (dernière ligne de la sortie : PUBLIC_SYNC_STATUS=<état>) et codes de sortie :
#   IN_SYNC           0   main public et image publiée correspondent au code libre courant
#   PR_OPEN           1   une PR de synchronisation à jour attend la fusion par un humain
#                         (0 avec --allow-pending-pr, avec un avertissement)
#   DRIFT             1   main public diffère du code libre, sans PR de synchronisation à jour
#   IMAGE_STALE       1   main public est à jour, mais l'image publiée ne vient pas de son
#                         dernier commit (ou n'est pas publique)
#   NOT_BOOTSTRAPPED  0   le dépôt public n'existe pas encore (1 avec --require-bootstrapped)
#   (erreur)          2   usage, réseau, réponse inattendue : on ne sait pas conclure
# --strict est le mode par défaut.
#
# Variables (toutes facultatives, injectables pour des tests hermétiques) :
#   PUBLIC_REPO         dépôt public                      (défaut gitfacet/gitfacet-server)
#   GITHUB_API_URL      API GitHub                        (défaut https://api.github.com)
#   GHCR_REGISTRY_URL   registre de l'image               (défaut https://ghcr.io)
#   GHCR_IMAGE          nom de l'image dans le registre   (défaut PUBLIC_REPO)
#   IMAGE_TAG           étiquette contrôlée               (défaut latest)
#   DOCKERHUB_REPO      dépôt Docker Hub (compte/dépôt) ; vide : Docker Hub non contrôlé
#   DOCKERHUB_API_URL   API Docker Hub                    (défaut https://hub.docker.com)
#   SYNC_BRANCH         branche de la PR de synchronisation (défaut sync/oss-main)
#   PUBLIC_API_TOKEN    jeton GitHub en lecture, pour éviter le plafond des appels anonymes ;
#                       envoyé à GITHUB_API_URL seulement, jamais aux registres
#   PUBLIC_EXPORT_DIR   export déjà assemblé à utiliser (sinon assemblé dans un dossier temporaire)
#   GITHUB_STEP_SUMMARY si défini (GitHub Actions), le rapport y est ajouté
#
# Outils : python3 (stdlib), et ceux de dist/assemble-public.sh. Compatible bash 3.2 (macOS).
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
  echo "verify-public-sync: PUBLIC_MANIFEST.json absent de $export_dir" >&2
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
report = []  # lignes (libellé, valeur)


class Unknown(Exception):
    """Impossible de conclure (réseau, réponse inattendue)."""


def note(label, value):
    report.append((label, value))


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def fetch(url, headers=None, ok=(200,), missing=(404,)):
    """Rend (code, corps, en-têtes). Les redirections sont suivies SANS en-tête d'identification
    (comme curl) : un jeton n'est jamais envoyé à un autre hôte que celui visé."""
    headers = dict(headers or {})
    headers.setdefault("User-Agent", "gitfacet-public-sync-check")
    for _ in range(5):
        if not url.startswith(("https://", "http://127.0.0.1:", "http://localhost:")):
            raise Unknown(f"adresse refusée (https exigé) : {url}")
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
            raise Unknown(f"{url} : réponse HTTP {e.code}")
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            raise Unknown(f"{url} : {e}")
    raise Unknown(f"{url} : trop de redirections")


def github(path, accept="application/vnd.github+json", missing=(404,)):
    headers = {"Accept": accept, "X-GitHub-Api-Version": "2022-11-28"}
    if TOKEN:
        headers["Authorization"] = f"Bearer {TOKEN}"
    return fetch(f"{API}{path}", headers, missing=missing)


def parse_json(body, what):
    try:
        return json.loads(body.decode("utf-8"))
    except (ValueError, UnicodeDecodeError):
        raise Unknown(f"{what} : JSON attendu")


def manifest_tree(ref):
    """oss_tree_sha256 du PUBLIC_MANIFEST.json du dépôt public à la référence donnée, ou None."""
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
    """Rend None si l'image publiée vient du dernier commit de main, sinon la raison."""
    scope = urllib.parse.quote(f"repository:{IMAGE}:pull", safe="")
    code, body, _ = fetch(f"{REGISTRY}/token?service=ghcr.io&scope={scope}", missing=(401, 403, 404))
    if code != 200:
        return f"image {IMAGE} absente ou non publique (jeton anonyme refusé, HTTP {code})"
    token = parse_json(body, "jeton du registre").get("token")
    if not token:
        return "le registre n'a pas rendu de jeton anonyme"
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
        return f"image {IMAGE}:{TAG} absente ou non publique (HTTP {code})"
    digest = "sha256:" + hashlib.sha256(body).hexdigest()
    note("Image GHCR", f"{IMAGE}:{TAG} @ {digest}")
    doc = parse_json(body, "manifeste de l'image")
    if "manifests" in doc:
        entries = [e for e in doc["manifests"]
                   if (e.get("platform") or {}).get("os") not in (None, "unknown")]
        chosen = next((e for e in entries if e["platform"].get("architecture") == "amd64"), None)
        chosen = chosen or (entries[0] if entries else None)
        if not chosen:
            return "index d'image sans manifeste de plateforme"
        code, body, _ = manifest(chosen["digest"])
        if code != 200:
            return f"manifeste de plateforme introuvable (HTTP {code})"
        doc = parse_json(body, "manifeste de plateforme")
    config_digest = (doc.get("config") or {}).get("digest")
    if not config_digest:
        return "manifeste d'image sans configuration"
    code, body, _ = fetch(f"{REGISTRY}/v2/{IMAGE}/blobs/{config_digest}", auth, missing=(401, 403, 404))
    if code != 200:
        return f"configuration de l'image introuvable (HTTP {code})"
    labels = (parse_json(body, "configuration de l'image").get("config") or {}).get("Labels") or {}
    revision = labels.get("org.opencontainers.image.revision")
    note("Commit de l'image", revision or "libellé absent")
    if revision != main_sha:
        return f"image construite depuis {revision or 'un commit inconnu'}, main public est à {main_sha}"
    tree_label = labels.get("io.gitfacet.oss-tree-sha256")
    if tree_label is not None and tree_label != main_tree:
        return f"libellé io.gitfacet.oss-tree-sha256 de l'image ({tree_label}) différent de main public"

    if HUB_REPO:
        tag = urllib.parse.quote(TAG, safe="")
        code, body, _ = fetch(f"{HUB_API}/v2/repositories/{HUB_REPO}/tags/{tag}")
        if code != 200:
            return f"Docker Hub : {HUB_REPO}:{TAG} absent (HTTP {code})"
        hub_digest = parse_json(body, "étiquette Docker Hub").get("digest")
        note("Image Docker Hub", f"{HUB_REPO}:{TAG} @ {hub_digest}")
        if hub_digest != digest:
            return f"Docker Hub : {HUB_REPO}:{TAG} ({hub_digest}) différent de GHCR ({digest})"
    else:
        note("Image Docker Hub", "non contrôlée (DOCKERHUB_REPO vide)")
    return None


def evaluate():
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", REPO):
        raise Unknown(f"PUBLIC_REPO invalide : {REPO}")
    if HUB_REPO and not re.fullmatch(r"[a-z0-9._-]+/[a-z0-9._-]+", HUB_REPO):
        raise Unknown(f"DOCKERHUB_REPO invalide : {HUB_REPO}")
    if not HEX64.match(LOCAL_TREE):
        raise Unknown("empreinte locale invalide")
    with open(os.path.join(env["SYNC_EXPORT_DIR"], "PUBLIC_MANIFEST.json"), encoding="utf-8") as f:
        local = json.load(f)
    if local.get("oss_tree_sha256") != LOCAL_TREE:
        raise Unknown("PUBLIC_MANIFEST.json local incohérent avec l'arbre exporté")
    note("Dépôt public", REPO)
    note("Code libre courant", f"{LOCAL_TREE} (commit {local.get('source_commit')})")

    code, body, _ = github(f"/repos/{REPO}")
    if code == 404:
        return "NOT_BOOTSTRAPPED", f"le dépôt {REPO} n'existe pas (ou n'est pas public)"
    if parse_json(body, "dépôt public").get("private"):
        return "NOT_BOOTSTRAPPED", f"le dépôt {REPO} existe mais n'est pas encore public"

    # 409 : dépôt vide (aucun commit).
    code, body, _ = github(f"/repos/{REPO}/commits/main", missing=(404, 409, 422))
    main_sha = parse_json(body, "commit de main").get("sha") if code == 200 else None
    main_tree, main_source = (None, None)
    if main_sha:
        main_tree, main_source = manifest_tree("main")
    note("main public", f"{main_tree or 'PUBLIC_MANIFEST.json absent'} (commit {main_sha or 'aucun'})")

    if main_tree == LOCAL_TREE:
        reason = image_state(main_sha, main_tree)
        if reason:
            return "IMAGE_STALE", reason
        return "IN_SYNC", "main public et image publiée correspondent au code libre courant"

    owner = REPO.split("/")[0]
    head = urllib.parse.quote(f"{owner}:{BRANCH}", safe="")
    code, body, _ = github(f"/repos/{REPO}/pulls?state=open&base=main&head={head}&per_page=20")
    pulls = parse_json(body, "liste des PR")
    if not isinstance(pulls, list):
        raise Unknown("liste des PR : tableau attendu")
    pulls = [p for p in pulls if ((p.get("head") or {}).get("ref") == BRANCH)]
    if pulls:
        pr = pulls[0]
        pr_tree, _ = manifest_tree(BRANCH)
        note("PR de synchronisation", f"#{pr.get('number')} {pr.get('html_url')} ({pr_tree or 'sans manifeste'})")
        if pr_tree == LOCAL_TREE:
            return "PR_OPEN", f"la PR #{pr.get('number')} porte le code libre courant et attend la fusion par un humain"
        return "DRIFT", f"la PR #{pr.get('number')} est ouverte mais ne porte pas le code libre courant"
    note("PR de synchronisation", "aucune PR ouverte")
    return "DRIFT", "main public diffère du code libre courant et aucune PR de synchronisation n'est ouverte"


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
print("=== Synchronisation du dépôt public ===")
for label, value in report:
    print(f"{label.ljust(width)} : {value}")
print(f"{'État'.ljust(width)} : {status} — {detail}")
if rc == 0 and status in ("PR_OPEN", "NOT_BOOTSTRAPPED"):
    print(f"AVERTISSEMENT : {status} toléré ({detail})")
    if env.get("GITHUB_ACTIONS") == "true":
        print(f"::warning title=Dépôt public {status}::{detail}")
elif rc != 0 and env.get("GITHUB_ACTIONS") == "true":
    print(f"::error title=Dépôt public {status}::{detail}")

summary = env.get("GITHUB_STEP_SUMMARY")
if summary:
    with open(summary, "a", encoding="utf-8") as f:
        f.write(f"### Synchronisation du dépôt public : `{status}`\n\n{detail}\n\n| | |\n|---|---|\n")
        for label, value in report:
            f.write(f"| {label} | {value} |\n")
        f.write(f"| Mode | {MODE}{' + require-bootstrapped' if REQUIRE_BOOTSTRAPPED else ''} |\n\n")

print(f"PUBLIC_SYNC_STATUS={status}")
sys.exit(rc)
PY
