#!/usr/bin/env bash
# Porte de sortie de l'export open source (dist/assemble-public.sh) vers le dépôt public
# gitfacet/gitfacet-server. Échoue au premier écart.
#
# Usage : tests/ci/verify-public-export.sh <EXPORT_DIR>
#
# 1. Audit statique des workflows destinés au dépôt public (dist/public-repo/.github/workflows) :
#    aucun déclencheur privilégié, aucun secret ni environnement dans ci.yml, publication confinée
#    au job `publish` de publish.yml, actions épinglées, jeton non conservé par checkout.
# 2. Rien de privé dans l'export : ni chemin, ni nom de paquet, ni symbole, ni nom de secret, ni
#    jeton.
# 3. Manifeste PUBLIC_MANIFEST.json cohérent avec l'arbre, espace de travail Cargo réduit aux
#    neuf paquets libres, politique des dépendances identique à celle de ce dépôt.
# 4. server/ et cli/ de l'export : cargo fmt, clippy, tests (--locked).
# 5. Image construite depuis l'export : démarrage, utilisateur 2001, /healthz.
# 6. trivy : configuration, secrets des sources, failles et secrets de l'image.
#
# Variables facultatives :
#   PUBLIC_EXPORT_IMAGE       image déjà construite depuis EXPORT_DIR (sinon `docker build`)
#   VERIFY_PUBLIC_TARGET_DIR  dossier de compilation cargo, hors de l'export
#   TRIVY_VERSION             version de l'image aquasec/trivy utilisée si `trivy` n'est pas installé
#
# Compatible bash 3.2 (macOS).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"

if [ "$#" -ne 1 ] || [ ! -d "$1" ]; then
  echo "usage: $0 <EXPORT_DIR>" >&2
  exit 2
fi
EXPORT_DIR="$(cd "$1" && pwd)"
PUBLIC_WORKFLOWS="$REPO_ROOT/dist/public-repo/.github/workflows"
ASSEMBLE="$REPO_ROOT/dist/assemble-public.sh"

fail() {
  echo "verify-public-export: ÉCHEC : $*" >&2
  exit 1
}

WORK="$(mktemp -d "${TMPDIR:-/tmp}/gitfacet-verify-public.XXXXXX")"
SMOKE_NAME="gitfacet-public-smoke-$$"
TRIVY_NAME="gitfacet-public-trivy-$$"
cleanup() {
  docker rm -f "$SMOKE_NAME" "$TRIVY_NAME" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

echo "=== 1. Workflows du dépôt public (audit statique) ==="
[ -f "$PUBLIC_WORKFLOWS/ci.yml" ] || fail "dist/public-repo/.github/workflows/ci.yml absent"
[ -f "$PUBLIC_WORKFLOWS/publish.yml" ] || fail "dist/public-repo/.github/workflows/publish.yml absent"
# Aucun Dockerfile sous dist/public-repo : celui du dépôt public vient de dist/Dockerfile.
if [ -n "$(find "$REPO_ROOT/dist/public-repo" -iname 'Dockerfile*' -print)" ]; then
  fail "Dockerfile interdit sous dist/public-repo (l'image publique vient de dist/Dockerfile)"
fi

python3 - "$PUBLIC_WORKFLOWS" "$WORK" <<'PY'
import glob, json, pathlib, re, subprocess, sys

root, work = sys.argv[1], sys.argv[2]

def parse_yaml(path):
    try:
        import yaml  # type: ignore
        with open(path, encoding="utf-8") as f:
            wf = yaml.safe_load(f)
    except ImportError:
        out = subprocess.check_output(
            ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", path],
            text=True,
        )
        wf = json.loads(out)
    # YAML 1.1 lit la clé `on` comme le booléen vrai (clé True en Python, "true" via ruby/JSON).
    for alias in (True, "true"):
        if alias in wf:
            wf["on"] = wf.pop(alias)
    return wf

def die(msg):
    sys.exit(f"verify-public-export: ÉCHEC : {msg}")

def triggers(wf):
    on = wf.get("on")
    if isinstance(on, str):
        return {on: None}
    if isinstance(on, list):
        return {k: None for k in on}
    return dict(on or {})

def dump(obj):
    # Texte de tout ce que GitHub exécute ou évalue (les commentaires YAML n'y sont pas).
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, default=str)

def env_name(job):
    env = job.get("environment")
    return env.get("name") if isinstance(env, dict) else env

SHA = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+@[0-9a-f]{40}$")
FORBIDDEN_TRIGGERS = ("pull_request_target", "workflow_run")

files = sorted(glob.glob(f"{root}/*.yml") + glob.glob(f"{root}/*.yaml"))
workflows = {pathlib.Path(p).name: parse_yaml(p) for p in files}
if set(workflows) != {"ci.yml", "publish.yml"}:
    die(f"workflows publics attendus : ci.yml et publish.yml, trouvés : {sorted(workflows)}")

for name, wf in workflows.items():
    text = dump(wf)
    trig = triggers(wf)
    for bad in FORBIDDEN_TRIGGERS:
        if bad in trig or bad in text:
            die(f"{name} : « {bad} » interdit (déclencheur à privilèges)")
    if wf.get("permissions") != {}:
        die(f"{name} : `permissions: {{}}` exigé au niveau du workflow")
    for job_id, job in (wf.get("jobs") or {}).items():
        if "permissions" not in job:
            die(f"{name}:{job_id} : permissions du job à déclarer explicitement")
        if job.get("uses"):
            die(f"{name}:{job_id} : workflow réutilisable interdit")
        if job.get("continue-on-error") not in (None, False):
            die(f"{name}:{job_id} : continue-on-error interdit")
        if "self-hosted" in dump(job.get("runs-on")):
            die(f"{name}:{job_id} : machine auto-hébergée interdite")
        for step in job.get("steps") or []:
            uses = str(step.get("uses") or "")
            w = step.get("with") or {}
            if step.get("continue-on-error") not in (None, False):
                die(f"{name}:{job_id} : étape en continue-on-error")
            if uses and not SHA.match(uses):
                die(f"{name}:{job_id} : action non épinglée par empreinte de 40 caractères : {uses}")
            if uses.startswith("actions/checkout@") and w.get("persist-credentials") is not False:
                die(f"{name}:{job_id} : actions/checkout sans persist-credentials: false")

# --- ci.yml : tourne sur du code non relu, ne détient rien. ---
ci = workflows["ci.yml"]
trig = triggers(ci)
if set(trig) != {"pull_request", "push"}:
    die(f"ci.yml : déclencheurs attendus pull_request et push, trouvés {sorted(trig)}")
if (trig.get("push") or {}).get("branches") != ["main"]:
    die("ci.yml : push limité à la branche main")
ci_text = dump(ci)
if "secrets." in ci_text or "secrets[" in ci_text:
    die("ci.yml : aucune référence à `secrets.` n'est permise")
for needle in ("github.token", "GITHUB_TOKEN", "id-token"):
    if needle in ci_text:
        die(f"ci.yml : « {needle} » interdit")
for job_id in ("manifest", "server", "cli", "security-rust", "security-config", "docker-build-and-scan"):
    if job_id not in ci["jobs"]:
        die(f"ci.yml : job {job_id} absent")
for job_id, job in ci["jobs"].items():
    if "environment" in job:
        die(f"ci.yml:{job_id} : `environment:` interdit")
    if job.get("permissions") not in ({}, {"contents": "read"}):
        die(f"ci.yml:{job_id} : permissions limitées à contents: read")
    for step in job.get("steps") or []:
        if str(step.get("uses") or "").startswith("docker/build-push-action@"):
            if (step.get("with") or {}).get("push") is not False:
                die(f"ci.yml:{job_id} : la construction Docker doit rester en push: false")
ci_runs = " ".join(str(s.get("run") or "") for j in ci["jobs"].values() for s in j.get("steps") or [])
for needle in ("cargo fmt --check", "cargo clippy --all-targets --locked -- -D warnings", "cargo test --locked",
               "cargo audit", "cargo deny", "trivy config", "trivy fs --scanners secret",
               "trivy image --exit-code 1", "actionlint", "zizmor --offline"):
    if needle not in ci_runs:
        die(f"ci.yml : contrôle « {needle} » absent")

# --- publish.yml : détient des droits, ne tourne jamais sur une PR. ---
pub = workflows["publish.yml"]
trig = triggers(pub)
if set(trig) != {"push", "workflow_dispatch"}:
    die(f"publish.yml : déclencheurs attendus push et workflow_dispatch, trouvés {sorted(trig)}")
push = trig.get("push") or {}
if push.get("branches") != ["main"] or push.get("tags") != ["v*.*.*"]:
    die("publish.yml : push limité à branches [main] et tags ['v*.*.*']")
if set(push) - {"branches", "tags"}:
    die("publish.yml : filtre de push inattendu")
if "pull_request" in dump(pub):
    die("publish.yml : « pull_request » interdit")
jobs = pub["jobs"]
if list(jobs) != ["verify", "publish", "verify-published"]:
    die(f"publish.yml : jobs attendus verify, publish, verify-published ; trouvés {list(jobs)}")
GUARDS = ("github.repository == 'gitfacet/gitfacet-server' &&", "github.ref == 'refs/heads/main'",
          "startsWith(github.ref, 'refs/tags/v')")
for job_id, job in jobs.items():
    cond = " ".join(str(job.get("if") or "").split())
    for g in GUARDS:
        if g not in cond:
            die(f"publish.yml:{job_id} : garde « {g} » absente de la condition du job")
    if "||" in cond.replace("github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/tags/v')", ""):
        die(f"publish.yml:{job_id} : la condition du job élargit la garde main / étiquette v")
    secrets_used = set(re.findall(r"secrets\.([A-Za-z0-9_]+)", dump(job)))
    if "secrets[" in dump(job) or "toJSON(secrets" in dump(job).replace(" ", ""):
        die(f"publish.yml:{job_id} : accès indirect aux secrets interdit")
    if job_id == "publish":
        if secrets_used != {"DOCKERHUB_TOKEN"}:
            die(f"publish.yml:publish : seul secrets.DOCKERHUB_TOKEN est permis, trouvés {sorted(secrets_used)}")
    else:
        if secrets_used:
            die(f"publish.yml:{job_id} : aucun secret permis, trouvés {sorted(secrets_used)}")
        if "environment" in job:
            die(f"publish.yml:{job_id} : `environment:` réservé au job publish")
        if "github.token" in dump(job) or "GITHUB_TOKEN" in dump(job):
            die(f"publish.yml:{job_id} : jeton du workflow interdit hors du job publish")

verify, publish, published = jobs["verify"], jobs["publish"], jobs["verify-published"]
if verify.get("permissions") != {"contents": "read"}:
    die("publish.yml:verify : permissions attendues contents: read")
if "needs" in verify:
    die("publish.yml:verify : ne dépend d'aucun job")
verify_runs = " ".join(str(s.get("run") or "") for s in verify.get("steps") or [])
for needle in ("cargo fmt --check", "cargo clippy --all-targets --locked -- -D warnings", "cargo test --locked",
               "trivy config", "trivy fs --scanners secret", "zizmor --offline", "merge-base --is-ancestor"):
    if needle not in verify_runs:
        die(f"publish.yml:verify : contrôle « {needle} » absent")

if publish.get("needs") not in ("verify", ["verify"]):
    die("publish.yml:publish : needs: [verify] exigé")
if env_name(publish) != "release":
    die("publish.yml:publish : environment: release exigé")
if publish.get("permissions") != {"contents": "read", "packages": "write", "id-token": "write", "attestations": "write"}:
    die("publish.yml:publish : permissions attendues contents: read, packages: write, id-token: write, attestations: write")
pub_uses = [str(s.get("uses") or "") for s in publish.get("steps") or []]
if not any(u.startswith("actions/attest-build-provenance@") for u in pub_uses):
    die("publish.yml:publish : actions/attest-build-provenance absent")
builds = [s for s in publish["steps"] if str(s.get("uses") or "").startswith("docker/build-push-action@")]
if len(builds) != 1:
    die("publish.yml:publish : une seule construction docker/build-push-action attendue")
bw = builds[0].get("with") or {}
if bw.get("push") is not True:
    die("publish.yml:publish : push: true attendu")
platforms = {p.strip() for p in str(bw.get("platforms") or "").split(",")}
if platforms != {"linux/amd64", "linux/arm64"}:
    die("publish.yml:publish : plateformes attendues linux/amd64,linux/arm64")
if "cache-from" in bw or "cache-to" in bw or bw.get("no-cache") is not True:
    die("publish.yml:publish : construction publiée sans cache exigée (no-cache: true, ni cache-from ni cache-to)")
if any("cache" in u.split("@")[0].lower() for u in pub_uses):
    die("publish.yml:publish : aucune action de cache dans le job de publication")
logins = [s for s in publish["steps"] if str(s.get("uses") or "").startswith("docker/login-action@")]
if len(logins) != 2:
    die("publish.yml:publish : deux connexions attendues (GHCR, Docker Hub)")
for s in logins:
    w = s.get("with") or {}
    if w.get("logout") is not True:
        die("publish.yml:publish : docker/login-action sans logout: true")
    if "secrets.DOCKERHUB_TOKEN" in str(w.get("password")) and not s.get("if"):
        die("publish.yml:publish : la connexion Docker Hub doit être conditionnelle")
labels = dump(publish)
for needle in ("org.opencontainers.image.revision", "org.opencontainers.image.source", "ghcr.io"):
    if needle not in labels:
        die(f"publish.yml:publish : « {needle} » absent")

if published.get("needs") not in ("publish", ["publish"]):
    die("publish.yml:verify-published : needs: [publish] exigé")
if published.get("permissions") != {}:
    die("publish.yml:verify-published : permissions: {} exigé")
pub_runs = " ".join(str(s.get("run") or "") for s in published.get("steps") or [])
for needle in ("docker pull", "@$DIGEST", "2001", "/healthz", "docker.io/"):
    if needle not in pub_runs:
        die(f"publish.yml:verify-published : contrôle « {needle} » absent")
if any(str(s.get("uses") or "").startswith("docker/login-action@") for s in published.get("steps") or []):
    die("publish.yml:verify-published : aucune connexion à un registre (tirage anonyme)")

# Contrôle du manifeste : même étape dans ci.yml (job manifest) et publish.yml (job verify).
# Son script est extrait pour être rejoué sur l'export (section 3) : il doit calculer la même
# empreinte que dist/assemble-public.sh.
MANIFEST_STEP = "Manifeste — empreinte de l'arbre"
def manifest_script(job, where):
    steps = [s for s in job.get("steps") or [] if s.get("name") == MANIFEST_STEP]
    if len(steps) != 1 or not steps[0].get("run"):
        die(f"{where} : étape « {MANIFEST_STEP} » absente")
    if steps[0].get("if") is not None:
        die(f"{where} : l'étape « {MANIFEST_STEP} » ne doit pas être conditionnelle")
    return steps[0]["run"]
ci_manifest = manifest_script(ci["jobs"]["manifest"], "ci.yml:manifest")
if manifest_script(verify, "publish.yml:verify") != ci_manifest:
    die("le contrôle du manifeste diffère entre ci.yml et publish.yml")
pathlib.Path(work, "manifest-check.sh").write_text(ci_manifest, encoding="utf-8")

print("Workflows publics conformes :", ", ".join(sorted(workflows)))
PY

if command -v actionlint >/dev/null 2>&1; then
  actionlint "$PUBLIC_WORKFLOWS"/*.yml
else
  echo "actionlint absent : contrôle sauté"
fi
if command -v zizmor >/dev/null 2>&1; then
  zizmor --offline "$PUBLIC_WORKFLOWS"
else
  echo "zizmor absent : contrôle sauté"
fi

echo "=== 2. Rien de privé dans l'export ==="
for forbidden in \
  .github .git web infra docs openspec site dist \
  server/crates/saas server/modules/tenant-saas server/modules/josh-pool \
  server/target cli/target
do
  [ ! -e "$EXPORT_DIR/$forbidden" ] || fail "chemin interdit dans l'export : $forbidden"
done
stray=$(find "$EXPORT_DIR" \( -name '*.local.env' -o -name '.env' -o -name '.env.*' -o -name 'hosts.json' \
  -o -name '*.tfstate' -o -name '*.tfvars' -o -name 'target' -o -name 'node_modules' \) -print)
[ -z "$stray" ] || fail "fichier ou dossier interdit dans l'export : $stray"
special=$(find "$EXPORT_DIR" ! -type f ! -type d -print)
[ -z "$special" ] || fail "lien ou fichier spécial dans l'export : $special"
# Clés : seules les clés d'essai des tests unitaires, à leur place connue.
pems=$(find "$EXPORT_DIR" -name '*.pem' ! -path "$EXPORT_DIR/server/modules/identity-oidc/tests/fixtures/*" -print)
[ -z "$pems" ] || fail "clé hors des fichiers d'essai : $pems"
keys=$(find "$EXPORT_DIR" \( -name '*.key' -o -name '*.p12' -o -name '*.pfx' -o -name 'id_rsa*' -o -name 'id_ed25519*' \) -print)
[ -z "$keys" ] || fail "fichier de clé dans l'export : $keys"

# Motifs interdits dans le contenu (expressions régulières étendues). Les jetons sont cherchés
# par leur forme réelle (préfixe + longueur), pas par leur seul préfixe.
scan_forbidden() {
  local label="$1" pattern="$2" hits
  hits=$(grep -rnE -- "$pattern" "$EXPORT_DIR" 2>/dev/null | cut -c1-240 | head -20 || true)
  if [ -n "$hits" ]; then
    printf '%s\n' "$hits" >&2
    fail "contenu interdit dans l'export ($label)"
  fi
}
scan_forbidden "module ou paquet privé" 'tenant[-_]saas|josh[-_]pool|crates/saas|gitfacet[-_]saas'
scan_forbidden "symbole privé" 'ClerkSaasResolver|JoshPool'
scan_forbidden "nom de secret privé" 'INTERNAL_API_SECRET|RAILWAY_API_TOKEN|GODADDY_API_TOKEN|CLOUDFLARE_API_TOKEN|CLERK_SECRET_KEY'
scan_forbidden "identifiant d'infrastructure privée" 'glorious-leech|0bd3c23c-5f19-401e-9671-801c378e8e30'
scan_forbidden "dépôt ou compte privé" 'eltonio450|git-acl-cd-e2e|gitfacet/gitfacet([^a-zA-Z0-9_-]|$)'
scan_forbidden "renvoi vers un dossier privé" '(^|[^[:alnum:]_.-])(web|infra|openspec)/|docs/(security|design)/|\.github'
scan_forbidden "jeton GitHub" 'gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}'
scan_forbidden "clé secrète sk_test_ / sk_live_" 'sk_(test|live)_[A-Za-z0-9]{8,}'
echo "Aucun chemin, paquet, symbole, secret ni jeton privé dans l'export"

echo "=== 3. Manifeste, espace de travail Cargo, politique des dépendances ==="
[ -f "$EXPORT_DIR/PUBLIC_MANIFEST.json" ] || fail "PUBLIC_MANIFEST.json absent"
tree_before=$("$ASSEMBLE" --tree-hash "$EXPORT_DIR")
python3 - "$EXPORT_DIR" "$tree_before" "$REPO_ROOT" <<'PY'
import json, pathlib, re, sys

export, tree, repo_root = pathlib.Path(sys.argv[1]), sys.argv[2], pathlib.Path(sys.argv[3])

def die(msg):
    sys.exit(f"verify-public-export: ÉCHEC : {msg}")

m = json.loads((export / "PUBLIC_MANIFEST.json").read_text(encoding="utf-8"))
if set(m) != {"schema_version", "repository", "source_commit", "oss_tree_sha256", "versions"}:
    die(f"PUBLIC_MANIFEST.json : champs inattendus {sorted(m)}")
if m["schema_version"] != 1:
    die("PUBLIC_MANIFEST.json : schema_version doit valoir 1")
if m["repository"] != "gitfacet/gitfacet-server":
    die("PUBLIC_MANIFEST.json : repository doit valoir gitfacet/gitfacet-server")
if not re.fullmatch(r"[0-9a-f]{40}|unknown", m["source_commit"]):
    die("PUBLIC_MANIFEST.json : source_commit doit être une empreinte de commit")
if m["oss_tree_sha256"] != tree:
    die(f"PUBLIC_MANIFEST.json : oss_tree_sha256 ne correspond pas à l'arbre ({tree} calculé)")
versions = {}
for line in (export / "versions.env").read_text(encoding="utf-8").splitlines():
    line = line.strip()
    if line and not line.startswith("#"):
        k, _, v = line.partition("=")
        versions[k] = v
if m["versions"] != versions or not versions:
    die("PUBLIC_MANIFEST.json : versions différentes de versions.env")

expected = {
    "crates/acl", "crates/core", "crates/gateway",
    "modules/identity-dev", "modules/identity-oidc", "modules/tenant-single",
    "modules/upstream-github", "modules/upstream-local-git", "modules/policy-josh",
}
cargo = (export / "server/Cargo.toml").read_text(encoding="utf-8")
mm = re.search(r"(?m)^members = \[(.*)\]$", cargo)
members = set(re.findall(r'"([^"]+)"', mm.group(1))) if mm else set()
if members != expected:
    die(f"server/Cargo.toml : membres inattendus {sorted(members ^ expected)}")
present = {str(p.parent.relative_to(export / "server")) for p in (export / "server").glob("*/*/Cargo.toml")}
if present != expected:
    die(f"server/ : paquets présents différents de la liste libre {sorted(present ^ expected)}")
lock = (export / "server/Cargo.lock").read_text(encoding="utf-8")
local = set(re.findall(r'(?m)^\[\[package\]\]\nname = "([^"]+)"\nversion = "[^"]+"\n(?!source = )', lock))
names = set()
for member in expected:
    t = (export / "server" / member / "Cargo.toml").read_text(encoding="utf-8")
    names.add(re.search(r'(?ms)^\[package\]\s.*?^name\s*=\s*"([^"]+)"', t).group(1))
if local != names:
    die(f"server/Cargo.lock : paquets locaux inattendus {sorted(local ^ names)}")

def rules(path):
    return [l.strip() for l in path.read_text(encoding="utf-8").splitlines() if l.strip() and not l.strip().startswith("#")]
if rules(export / "deny.toml") != rules(repo_root / "deny.toml"):
    die("deny.toml de l'export : règles différentes de deny.toml à la racine de ce dépôt (mettre dist/public-repo/deny.toml à jour)")

lic = (export / "LICENSE").read_text(encoding="utf-8")
if "MIT License" not in lic or "GitFacet contributors" not in lic:
    die("LICENSE : licence MIT au nom de « GitFacet contributors » attendue")
print("Manifeste cohérent, oss_tree_sha256 =", tree)
PY
# Le contrôle « manifeste » des workflows publics accepte cet export (même calcul d'empreinte).
(cd "$EXPORT_DIR" && bash "$WORK/manifest-check.sh") || fail "le contrôle du manifeste des workflows publics refuse l'export"
[ -x "$EXPORT_DIR/entrypoint.sh" ] || fail "entrypoint.sh doit être exécutable"
sh -n "$EXPORT_DIR/entrypoint.sh"
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck -s sh "$EXPORT_DIR/entrypoint.sh"
fi

echo "=== 4. Rust : server/ et cli/ de l'export (fmt, clippy, tests, --locked) ==="
TARGET_ROOT="${VERIFY_PUBLIC_TARGET_DIR:-${TMPDIR:-/tmp}/gitfacet-public-verify-target}"
for crate_dir in server cli; do
  echo "--- $crate_dir"
  (
    cd "$EXPORT_DIR/$crate_dir"
    export CARGO_TARGET_DIR="$TARGET_ROOT/$crate_dir"
    cargo fmt --check
    cargo clippy --all-targets --locked -- -D warnings
    cargo test --locked
  )
done

echo "=== 5. Image construite depuis l'export : démarrage, utilisateur 2001, /healthz ==="
if docker compose version >/dev/null 2>&1; then
  docker compose -f "$EXPORT_DIR/docker-compose.yml" config -q
  docker compose -f "$EXPORT_DIR/docker-compose.yml" --profile compose config -q
else
  echo "docker compose absent : validation de docker-compose.yml sautée"
fi
IMG="${PUBLIC_EXPORT_IMAGE:-}"
if [ -z "$IMG" ]; then
  IMG=gitfacet-server-public:verify
  docker build -t "$IMG" "$EXPORT_DIR"
fi
if out=$(docker run --rm -e IDENTITY_PROVIDER=dev "$IMG" 2>&1); then
  fail "l'image a démarré sans dépôt configuré"
fi
printf '%s\n' "$out" | grep -Eq 'GITACL_REPO.*est obligatoire' || { echo "$out"; fail "refus sans dépôt : message inattendu"; }
user=$(docker inspect --format '{{.Config.User}}' "$IMG")
[ "$user" = "2001:2001" ] || fail "utilisateur de l'image : « $user » (2001:2001 attendu)"
docker run -d --name "$SMOKE_NAME" -p 127.0.0.1::19090 \
  -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
  -e GITHUB_REPO=https://github.com/test/repo -e PORT=19090 \
  -e JOSH_REMOTE=http://127.0.0.1:1 "$IMG" >/dev/null
host_port=$(docker port "$SMOKE_NAME" 19090/tcp | head -1 | sed 's/.*://')
code=000
for _ in $(seq 1 30); do
  code=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:${host_port}/healthz" || true)
  [ "$code" = 200 ] && break
  sleep 1
done
uid=$(docker exec "$SMOKE_NAME" id -u || true)
if [ "$code" != 200 ] || [ "$uid" != 2001 ]; then
  docker logs "$SMOKE_NAME" >&2 || true
  fail "démarrage : /healthz=$code, UID=$uid (200 et 2001 attendus)"
fi
docker rm -f "$SMOKE_NAME" >/dev/null
echo "Image $IMG : refus sans dépôt, utilisateur 2001:2001, UID 2001, /healthz=200"

echo "=== 6. trivy : configuration, secrets des sources, image ==="
TRIVY_DOCKER_IMAGE="aquasec/trivy:${TRIVY_VERSION:-0.76.2}"
# trivy installé : lancé tel quel. Sinon : image officielle, l'export étant copié dans le
# conteneur (docker cp), ce qui marche aussi quand Docker ne voit pas le dossier de l'hôte.
# Dans les arguments, @ROOT@ désigne l'export.
run_trivy() {
  local args=() a
  if command -v trivy >/dev/null 2>&1; then
    for a in "$@"; do args+=("${a//@ROOT@/$EXPORT_DIR}"); done
    trivy "${args[@]}"
    return
  fi
  for a in "$@"; do args+=("${a//@ROOT@//src}"); done
  docker rm -f "$TRIVY_NAME" >/dev/null 2>&1 || true
  docker create --name "$TRIVY_NAME" -v gitfacet-trivy-cache:/root/.cache "$TRIVY_DOCKER_IMAGE" "${args[@]}" >/dev/null
  docker cp -q "$EXPORT_DIR/." "$TRIVY_NAME:/src"
  if [ -f "$WORK/image.tar" ]; then
    docker cp -q "$WORK/image.tar" "$TRIVY_NAME:/image.tar"
  fi
  local rc=0
  docker start -a "$TRIVY_NAME" || rc=$?
  docker rm -f "$TRIVY_NAME" >/dev/null 2>&1 || true
  return "$rc"
}
run_trivy config --exit-code 1 --severity HIGH,CRITICAL @ROOT@
run_trivy fs --scanners secret --exit-code 1 @ROOT@
if command -v trivy >/dev/null 2>&1; then
  image_ref=("$IMG")
else
  docker save "$IMG" -o "$WORK/image.tar"
  image_ref=(--input /image.tar)
fi
run_trivy image --exit-code 1 --severity HIGH,CRITICAL --ignore-unfixed --ignorefile @ROOT@/.trivyignore "${image_ref[@]}"
run_trivy image --scanners secret --exit-code 1 "${image_ref[@]}"

# Les contrôles n'ont rien écrit dans l'export.
tree_after=$("$ASSEMBLE" --tree-hash "$EXPORT_DIR")
[ "$tree_before" = "$tree_after" ] || fail "l'export a été modifié pendant les contrôles"
[ ! -e "$EXPORT_DIR/server/target" ] && [ ! -e "$EXPORT_DIR/cli/target" ] || fail "dossier target créé dans l'export"

echo "verify-public-export: OK ($EXPORT_DIR, oss_tree_sha256=$tree_after)"
